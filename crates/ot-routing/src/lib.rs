//! Планування маршруту для великогабаритного автопоїзда.
//!
//! Пошук найкоротшого шляху (Дейкстра по ребрах, щоб враховувати повороти) лише ребрами,
//! що пропускають габарит і масу; зони мінної небезпеки виключаються повністю.

use ot_core::geo::deflection_deg;
use ot_core::{Convoy, Error, LatLon, LocalFrame, Result};
use ot_hazards::{HazardIndex, MINE_DISCLAIMER};
use ot_maps::{Dem, RoadNetwork};
use ot_rules::RouteFacts;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

#[derive(Clone, Debug, Serialize)]
pub struct RoutingOptions {
    pub height_margin_m: f64,
    /// Сумарний запас по ширині.
    pub width_margin_m: f64,
    pub max_grade_pct: f64,
    /// Ґрунтові дороги дозволені лише до цієї маси.
    pub unpaved_max_mass_t: f64,
    /// Для довгих поїздів — найбільший кут повороту на перехресті.
    pub max_deflection_deg: f64,
    /// Довжина, з якої діє обмеження кута повороту.
    pub long_vehicle_m: f64,
    /// Еквівалент у метрах за поворот на 90°.
    pub turn_penalty_m: f64,
    /// Чи можна планувати проїзд під ЛЕП, нижчою за габарит (з тимчасовим підняттям дротів).
    pub allow_power_line_lift: bool,
}

impl Default for RoutingOptions {
    fn default() -> Self {
        Self {
            height_margin_m: 0.1,
            width_margin_m: 0.5,
            max_grade_pct: 8.0,
            unpaved_max_mass_t: 20.0,
            max_deflection_deg: 120.0,
            long_vehicle_m: 16.0,
            turn_penalty_m: 150.0,
            allow_power_line_lift: false,
        }
    }
}

impl RoutingOptions {
    pub fn from_limits(l: &ot_rules::Limits) -> Self {
        Self {
            height_margin_m: l.clearance_height_margin_m,
            width_margin_m: l.clearance_width_margin_m,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum BlockReason {
    Height,
    Width,
    Weight,
    AxleLoad,
    PowerLine,
    Unpaved,
    Grade,
    Hazard,
}

impl BlockReason {
    pub fn label_uk(&self) -> &'static str {
        match self {
            BlockReason::Height => "низька споруда (міст, шляхопровід, тунель)",
            BlockReason::Width => "вузька ділянка",
            BlockReason::Weight => "обмеження маси",
            BlockReason::AxleLoad => "обмеження навантаження на вісь",
            BlockReason::PowerLine => "низька ЛЕП / контактна мережа",
            BlockReason::Unpaved => "ґрунтова дорога для важкого поїзда",
            BlockReason::Grade => "крутий ухил",
            BlockReason::Hazard => "небезпечна зона (мінна небезпека, ліс, насип, закритий район)",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct StructureOnRoute {
    pub kind: String,
    pub road: String,
    pub location: LatLon,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct RouteLeg {
    pub road: String,
    pub length_m: f64,
    pub from: LatLon,
    pub to: LatLon,
    pub region: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RoutePlan {
    pub from: LatLon,
    pub to: LatLon,
    pub polyline: Vec<LatLon>,
    pub legs: Vec<RouteLeg>,
    pub length_m: f64,
    pub est_hours: f64,
    pub structures: Vec<StructureOnRoute>,
    pub regions: Vec<String>,
    pub urban: bool,
    pub nearest_explosive_m: Option<f64>,
    pub max_grade_pct: Option<f64>,
    pub warnings: Vec<String>,
    /// Скільки ребер графа виключено і чому (для пояснення об'їздів).
    pub excluded: BTreeMap<String, usize>,
}

impl RoutePlan {
    pub fn route_facts(&self) -> RouteFacts {
        RouteFacts {
            regions: self.regions.clone(),
            rail_crossings: self
                .structures
                .iter()
                .filter(|s| s.kind == "залізничний переїзд")
                .count(),
            bridges: self
                .structures
                .iter()
                .filter(|s| s.kind == "міст / шляхопровід")
                .count(),
            power_lines: self
                .structures
                .iter()
                .filter(|s| s.kind == "ЛЕП / контактна мережа")
                .count(),
            near_mine_zone: self.nearest_explosive_m.is_some_and(|d| d < 5_000.0),
            urban: self.urban,
        }
    }
}

struct EdgeEval {
    blocked: Vec<BlockReason>,
    factor: f64,
    warnings: Vec<String>,
    nearest_explosive_m: Option<f64>,
    grade: Option<f64>,
}

pub struct Planner<'a> {
    pub roads: &'a RoadNetwork,
    pub hazards: &'a HazardIndex,
    pub dem: Option<&'a Dem>,
}

#[derive(PartialEq)]
struct State {
    cost: f64,
    edge: usize,
}
impl Eq for State {}
impl Ord for State {
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.total_cmp(&self.cost).then(self.edge.cmp(&o.edge))
    }
}
impl PartialOrd for State {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl<'a> Planner<'a> {
    pub fn new(roads: &'a RoadNetwork, hazards: &'a HazardIndex, dem: Option<&'a Dem>) -> Self {
        Self {
            roads,
            hazards,
            dem,
        }
    }

    fn eval_edge(&self, ei: usize, c: &Convoy, o: &RoutingOptions) -> EdgeEval {
        let e = &self.roads.edges[ei];
        let a = &e.attrs;
        let mut blocked = Vec::new();
        if a.max_height_m
            .is_some_and(|h| c.height_m + o.height_margin_m > h)
        {
            blocked.push(BlockReason::Height);
        }
        if a.max_width_m
            .is_some_and(|w| c.width_m + o.width_margin_m > w)
        {
            blocked.push(BlockReason::Width);
        }
        if a.max_weight_t.is_some_and(|w| c.gross_mass_t > w) {
            blocked.push(BlockReason::Weight);
        }
        if a.max_axle_t.is_some_and(|w| c.max_axle_load_t() > w) {
            blocked.push(BlockReason::AxleLoad);
        }
        if !o.allow_power_line_lift
            && a.power_line_height_m
                .is_some_and(|h| c.height_m + o.height_margin_m > h)
        {
            blocked.push(BlockReason::PowerLine);
        }
        if !a.paved && c.gross_mass_t > o.unpaved_max_mass_t {
            blocked.push(BlockReason::Unpaved);
        }
        let grade = self.dem.and_then(|d| d.max_grade_pct(&e.geometry, 50.0));
        if grade.is_some_and(|g| g > o.max_grade_pct) {
            blocked.push(BlockReason::Grade);
        }
        let hz = self.hazards.evaluate_polyline(&e.geometry);
        if !hz.blocked_by.is_empty() {
            blocked.push(BlockReason::Hazard);
        }
        let mut factor = hz.cost_factor;
        if !a.paved {
            factor *= 1.5;
        }
        if a.urban {
            factor *= 1.3;
        }
        if let Some(g) = grade {
            factor *= 1.0 + (g / o.max_grade_pct).powi(2) * 0.5;
        }
        EdgeEval {
            blocked,
            factor,
            warnings: hz.warnings,
            nearest_explosive_m: hz.nearest_explosive_m,
            grade,
        }
    }

    /// Найкоротший допустимий маршрут від `from` до `to`.
    pub fn plan(
        &self,
        from: LatLon,
        to: LatLon,
        c: &Convoy,
        o: &RoutingOptions,
    ) -> Result<RoutePlan> {
        let (s, ds) = self
            .roads
            .nearest_node(&from)
            .ok_or_else(|| Error::NotFound("дорожній граф порожній".into()))?;
        let (t, dt) = self
            .roads
            .nearest_node(&to)
            .ok_or_else(|| Error::NotFound("дорожній граф порожній".into()))?;
        let evals: Vec<EdgeEval> = (0..self.roads.edges.len())
            .map(|i| self.eval_edge(i, c, o))
            .collect();
        let mut excluded: BTreeMap<String, usize> = BTreeMap::new();
        for ev in &evals {
            for r in &ev.blocked {
                *excluded.entry(r.label_uk().to_string()).or_default() += 1;
            }
        }
        let frame = LocalFrame::new(from);
        let xy = |p: &LatLon| frame.to_xy(p);
        let n = self.roads.edges.len();
        let mut dist = vec![f64::INFINITY; n];
        let mut prev: Vec<Option<usize>> = vec![None; n];
        let mut heap = BinaryHeap::new();
        for &ei in &self.roads.out[s] {
            if evals[ei].blocked.is_empty() {
                let cost = self.roads.edges[ei].length_m * evals[ei].factor;
                if cost < dist[ei] {
                    dist[ei] = cost;
                    heap.push(State { cost, edge: ei });
                }
            }
        }
        let long = c.length_m > o.long_vehicle_m;
        let mut best_end: Option<usize> = None;
        while let Some(State { cost, edge }) = heap.pop() {
            if cost > dist[edge] {
                continue;
            }
            let e = &self.roads.edges[edge];
            if e.to == t {
                best_end = Some(edge);
                break;
            }
            let g = &e.geometry;
            let (p0, p1) = (xy(&g[g.len() - 2]), xy(&g[g.len() - 1]));
            for &ni in &self.roads.out[e.to] {
                if !evals[ni].blocked.is_empty() {
                    continue;
                }
                let ne = &self.roads.edges[ni];
                if ne.to == e.from && ne.geometry.len() == g.len() {
                    continue; // розворот на тому ж відрізку
                }
                let p2 = xy(&ne.geometry[1]);
                let defl = deflection_deg(p0, p1, p2);
                if long && defl > o.max_deflection_deg {
                    continue;
                }
                let nc = cost
                    + ne.length_m * evals[ni].factor
                    + o.turn_penalty_m * (defl / 90.0).powi(2);
                if nc < dist[ni] {
                    dist[ni] = nc;
                    prev[ni] = Some(edge);
                    heap.push(State { cost: nc, edge: ni });
                }
            }
        }
        let Some(end) = best_end else {
            let reasons: Vec<String> = excluded.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            return Err(Error::NotFound(format!(
                "допустимого маршруту немає. Виключені ділянки — {}. Спробуйте інший тягач/трал, розбирання вантажу або погодження підняття дротів",
                if reasons.is_empty() { "немає".into() } else { reasons.join("; ") }
            )));
        };
        let mut chain = vec![end];
        while let Some(p) = prev[*chain.last().expect("непорожній")] {
            chain.push(p);
        }
        chain.reverse();

        let mut polyline = Vec::new();
        let mut legs: Vec<RouteLeg> = Vec::new();
        let mut structures = Vec::new();
        let mut regions: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut nearest: Option<f64> = None;
        let mut max_grade: Option<f64> = None;
        let mut urban = false;
        let mut hours = 0.0;
        for &ei in &chain {
            let e = &self.roads.edges[ei];
            let a = &e.attrs;
            let ev = &evals[ei];
            if polyline.is_empty() {
                polyline.extend_from_slice(&e.geometry);
            } else {
                polyline.extend_from_slice(&e.geometry[1..]);
            }
            match legs.last_mut() {
                Some(l) if l.road == a.name => {
                    l.length_m += e.length_m;
                    l.to = *e.geometry.last().expect("ребро має точки");
                }
                _ => legs.push(RouteLeg {
                    road: a.name.clone(),
                    length_m: e.length_m,
                    from: e.geometry[0],
                    to: *e.geometry.last().expect("ребро має точки"),
                    region: a.region.clone(),
                }),
            }
            if let Some(r) = &a.region {
                if regions.last() != Some(r) && !regions.contains(r) {
                    regions.push(r.clone());
                }
            }
            urban |= a.urban;
            let mid = e.geometry[e.geometry.len() / 2];
            if a.bridge {
                let detail =
                    format!(
                        "{}{}",
                        a.max_height_m
                            .map(|h| format!(
                                "габарит по висоті {h:.2} м (запас {:.2} м); ",
                                h - c.height_m
                            ))
                            .unwrap_or_default(),
                        a.max_weight_t
                            .map(|w| format!("обмеження маси {w:.0} т"))
                            .unwrap_or_else(
                                || "обмеження маси не вказане — уточнити у власника".into()
                            )
                    );
                structures.push(StructureOnRoute {
                    kind: "міст / шляхопровід".into(),
                    road: a.name.clone(),
                    location: mid,
                    detail,
                });
            } else if let Some(h) = a.max_height_m {
                structures.push(StructureOnRoute {
                    kind: "обмеження висоти".into(),
                    road: a.name.clone(),
                    location: mid,
                    detail: format!("{h:.2} м, запас {:.2} м", h - c.height_m),
                });
            }
            if a.rail_crossing {
                structures.push(StructureOnRoute {
                    kind: "залізничний переїзд".into(),
                    road: a.name.clone(),
                    location: mid,
                    detail: "потрібна заявка до власника переїзду, якщо габарит/маса понад пороги"
                        .into(),
                });
            }
            if let Some(h) = a.power_line_height_m {
                structures.push(StructureOnRoute {
                    kind: "ЛЕП / контактна мережа".into(),
                    road: a.name.clone(),
                    location: mid,
                    detail: format!("висота дротів {h:.2} м, запас {:.2} м", h - c.height_m),
                });
            }
            for w in &ev.warnings {
                if !warnings.contains(w) {
                    warnings.push(w.clone());
                }
            }
            if let Some(d) = ev.nearest_explosive_m {
                nearest = Some(nearest.map_or(d, |x: f64| x.min(d)));
            }
            if let Some(g) = ev.grade {
                max_grade = Some(max_grade.map_or(g, |x: f64| x.max(g)));
            }
            let speed = if a.urban {
                30.0f64.min(c.max_speed_kmh)
            } else if a.paved {
                c.max_speed_kmh
            } else {
                20.0f64.min(c.max_speed_kmh)
            };
            hours += e.length_m / 1000.0 / speed.max(1.0);
        }
        // однакові споруди з двох напрямків не дублюємо
        structures.dedup_by(|a, b| {
            a.kind == b.kind && a.road == b.road && a.location.haversine_m(&b.location) < 50.0
        });
        if ds > 500.0 || dt > 500.0 {
            warnings.push(format!("Початок або кінець далеко від дороги в карті ({ds:.0} м / {dt:.0} м) — перевірте під'їзд вручну"));
        }
        if self.hazards.explosive_zone_count() > 0 || nearest.is_some() {
            warnings.push(MINE_DISCLAIMER.to_string());
        }
        let length_m = chain.iter().map(|&e| self.roads.edges[e].length_m).sum();
        Ok(RoutePlan {
            from,
            to,
            polyline,
            legs,
            length_m,
            est_hours: hours,
            structures,
            regions,
            urban,
            nearest_explosive_m: nearest,
            max_grade_pct: max_grade,
            warnings,
            excluded,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ot_core::Axle;
    use ot_hazards::{HazardKind, HazardZone, Policy};
    use ot_maps::geojson::parse;

    /// Дві дороги з A у B: пряма (низький міст 4.2 м) і об'їзна. Третя дорога — через мінну зону.
    fn network() -> RoadNetwork {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Пряма","region":"Київська"},"geometry":{"type":"LineString","coordinates":[[30.00,50.00],[30.05,50.00]]}},
          {"type":"Feature","properties":{"name":"Шляхопровід","bridge":"yes","maxheight":4.2,"region":"Київська"},"geometry":{"type":"LineString","coordinates":[[30.05,50.00],[30.06,50.00]]}},
          {"type":"Feature","properties":{"name":"Пряма","region":"Київська"},"geometry":{"type":"LineString","coordinates":[[30.06,50.00],[30.10,50.00]]}},
          {"type":"Feature","properties":{"name":"Об'їзна","region":"Київська"},"geometry":{"type":"LineString","coordinates":[[30.00,50.00],[30.05,50.03],[30.10,50.00]]}},
          {"type":"Feature","properties":{"name":"Через поле","region":"Житомирська"},"geometry":{"type":"LineString","coordinates":[[30.00,50.00],[30.05,49.98],[30.10,50.00]]}}
        ]}"#;
        RoadNetwork::from_features(&parse(t).unwrap().0)
    }

    fn convoy(height: f64) -> Convoy {
        Convoy {
            tractor: "t".into(),
            tractor_plate: String::new(),
            trailer: None,
            trailer_plate: None,
            length_m: 20.0,
            width_m: 3.0,
            height_m: height,
            gross_mass_t: 40.0,
            axles: vec![Axle {
                spacing_m: 0.0,
                load_t: 40.0,
                wheels: 4,
                driving: true,
            }],
            front_overhang_m: 0.0,
            rear_overhang_m: 0.0,
            min_turn_radius_m: 12.0,
            max_speed_kmh: 50.0,
        }
    }

    fn mines() -> HazardIndex {
        let ring = vec![
            LatLon::new(49.97, 30.04),
            LatLon::new(49.97, 30.06),
            LatLon::new(49.99, 30.06),
            LatLon::new(49.99, 30.04),
            LatLon::new(49.97, 30.04),
        ];
        let z = HazardZone {
            id: "демо-зона".into(),
            kind: HazardKind::MineSuspected,
            rings: vec![ring],
            source: "тест".into(),
            source_date: Some("2026-12-18".into()),
            note: String::new(),
        };
        HazardIndex::new(vec![z], Policy::default(), LatLon::new(50.0, 30.0))
    }

    #[test]
    fn low_load_goes_straight_tall_load_detours_and_never_through_mines() {
        let roads = network();
        let hz = mines();
        let p = Planner::new(&roads, &hz, None);
        let a = LatLon::new(50.0, 30.0);
        let b = LatLon::new(50.0, 30.10);
        let low = p
            .plan(a, b, &convoy(3.8), &RoutingOptions::default())
            .unwrap();
        assert!(
            low.legs.iter().any(|l| l.road == "Шляхопровід"),
            "{:?}",
            low.legs
        );
        assert!(low
            .structures
            .iter()
            .any(|s| s.kind == "міст / шляхопровід"));
        let tall = p
            .plan(a, b, &convoy(4.5), &RoutingOptions::default())
            .unwrap();
        assert!(
            tall.legs
                .iter()
                .all(|l| l.road != "Шляхопровід" && l.road != "Через поле"),
            "{:?}",
            tall.legs
        );
        assert!(tall.legs.iter().any(|l| l.road == "Об'їзна"));
        assert!(tall.excluded.keys().any(|k| k.contains("низька споруда")));
        assert!(tall.excluded.keys().any(|k| k.contains("небезпечна зона")));
        assert!(tall.warnings.iter().any(|w| w.contains("не виявляє мін")));
        let facts = tall.route_facts();
        assert_eq!(facts.regions, vec!["Київська".to_string()]);
    }

    #[test]
    fn no_route_explains_why() {
        let roads = network();
        let hz = mines();
        let c = convoy(4.5);
        let o = RoutingOptions::default();
        // робимо всі дороги ґрунтовими — важкий поїзд не проїде ніде
        let mut roads2 = roads.clone();
        for e in &mut roads2.edges {
            e.attrs.paved = false;
        }
        let p2 = Planner::new(&roads2, &hz, None);
        let err = p2
            .plan(LatLon::new(50.0, 30.0), LatLon::new(50.0, 30.1), &c, &o)
            .unwrap_err();
        assert!(err.to_string().contains("ґрунтова"), "{err}");
    }
}
