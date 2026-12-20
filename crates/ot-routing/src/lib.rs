//! Планування маршруту для великогабаритного автопоїзда.
//!
//! Пошук найкоротшого шляху (Дейкстра по ребрах, щоб враховувати повороти) лише ребрами,
//! що пропускають габарит і масу; зони мінної небезпеки виключаються повністю.
//!
//! З картою місцевості ([`Planner::with_terrain`]) враховується ще й те, що обабіч і над дорогою:
//! крони над дорогою й антидронові сітки (замір лідаром), вода й болота біля узбіччя, заплави,
//! ґрунтовки через поле; а якщо точка відправлення чи призначення поза дорогою — під'їзд полем
//! ([`offroad::plan_access`]).

pub mod offroad;
pub mod roadside;

pub use offroad::AccessPlan;
pub use roadside::Roadside;

use ot_core::geo::deflection_deg;
use ot_core::{Convoy, Error, LatLon, LocalFrame, Result};
use ot_hazards::{HazardIndex, MINE_DISCLAIMER};
use ot_maps::terrain::{OffroadPolicy, LIMITS_UK};
use ot_maps::{ElevationModel, RoadNetwork, Terrain};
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
    /// Додаткова «вартість» у метрах за проїзд під спорудою чи дротами, висота яких у карті невідома
    /// (так маршрут віддає перевагу ділянкам з відомими габаритами).
    pub unknown_clearance_penalty_m: f64,
    /// Повністю виключати ділянки з невідомою висотою споруд і дротів.
    pub block_unknown_clearance: bool,
    /// Чи виключати круті ділянки, якщо ухил узято з моделі поверхні (DSM, наприклад Copernicus).
    /// За замовчуванням ні: край лісу чи забудови в DSM виглядає як крутий схил, тому такий ухил
    /// лише робить ділянку «дорожчою» й потрапляє в попередження.
    pub dsm_grade_blocks: bool,
    /// Додаткова «вартість» за ділянку, де за супутниковою картою крони змикаються над дорогою.
    pub canopy_penalty_m: f64,
    /// Від краю габариту до місця, де дивимось «обабіч дороги», м.
    pub roadside_offset_m: f64,
    /// Правила проїзду поза дорогою (поля, луки, заплави).
    pub offroad: OffroadPolicy,
    /// З якої відстані від дороги будувати під'їзд поза дорогою, м.
    pub access_threshold_m: f64,
    pub access_cell_m: f64,
    pub access_margin_m: f64,
    pub access_max_extent_m: f64,
    /// Скільки метрів обабіч рову чи насипу з OSM не їхати.
    pub obstacle_buffer_m: f64,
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
            unknown_clearance_penalty_m: 2_000.0,
            block_unknown_clearance: false,
            dsm_grade_blocks: false,
            canopy_penalty_m: 500.0,
            roadside_offset_m: 6.0,
            offroad: OffroadPolicy::default(),
            access_threshold_m: 150.0,
            access_cell_m: 10.0,
            access_margin_m: 250.0,
            access_max_extent_m: 6_000.0,
            obstacle_buffer_m: 3.0,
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
    Access,
    UnknownClearance,
    WetGround,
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
            BlockReason::Access => "заборона руху вантажівок (знак, приватна дорога)",
            BlockReason::UnknownClearance => "споруда, дроти, сітка чи крони з невідомою висотою",
            BlockReason::WetGround => {
                "ґрунтовка через болото чи перезволожений ґрунт (супутникові дані)"
            }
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
    /// Звідки дані доріг (наприклад, "OpenStreetMap") і обов'язкова атрибуція.
    pub data_sources: Vec<String>,
    pub attribution: Vec<String>,
    /// Що обабіч і над дорогою за супутниковими даними (якщо їх завантажено).
    pub terrain: Option<TerrainReport>,
    /// Під'їзд поза дорогою на початку й у кінці, якщо точки далеко від доріг.
    pub access: Vec<AccessPlan>,
    /// Індекси ребер дорожнього графа по черзі (для подальших перевірок, наприклад дротів над дорогою).
    #[serde(skip)]
    pub edges: Vec<usize>,
}

/// Назва «місцевість змінилася після 2021» у списку споруд.
pub const CHANGED: &str = "місцевість змінилася після 2021";

/// Підсумок по місцевості вздовж маршруту.
#[derive(Clone, Debug, Default, Serialize)]
pub struct TerrainReport {
    pub sources: Vec<String>,
    /// Ділянок, де крони змикаються над дорогою (замір лідаром).
    pub canopy_sections: usize,
    /// Ділянок під сітками чи іншими позначеними нависаннями.
    pub overhead_sections: usize,
    pub soft_shoulder_km: f64,
    pub flood_km: f64,
    pub forest_tight_km: f64,
    pub unpaved_field_km: f64,
    /// Ділянок, де місцевість на дорозі чи обабіч змінилася після 2021 року (за свіжим знімком).
    pub changed_sections: usize,
    /// Чого на цих даних не видно.
    pub limits: Vec<String>,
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
    /// Додаток до вартості в метрах (невідома висота).
    extra_m: f64,
    unknown_clearance: bool,
    warnings: Vec<String>,
    nearest_explosive_m: Option<f64>,
    grade: Option<f64>,
    /// Крони над дорогою за супутниковою картою: частка ділянки й перше місце.
    canopy: Option<(f32, f32, Option<LatLon>)>,
    /// Метри з м'яким узбіччям, паводком, лісом упритул; польова ґрунтовка.
    soft_shoulder: f32,
    flood: f32,
    forest_tight: f32,
    field_unpaved: bool,
    /// Зміна місцевості після 2021 року на дорозі чи обабіч: метри й перша зміна.
    changed: Option<(f32, LatLon, ot_maps::terrain::ChangeInfo)>,
}

pub struct Planner<'a> {
    pub roads: &'a RoadNetwork,
    pub hazards: &'a HazardIndex,
    pub dem: Option<&'a dyn ElevationModel>,
    pub terrain: Option<&'a Terrain>,
}

fn no_route(excluded: &BTreeMap<String, usize>) -> Error {
    let reasons: Vec<String> = excluded.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    Error::NotFound(format!(
        "допустимого маршруту немає. Виключені ділянки — {}. Спробуйте інший тягач/трал, розбирання вантажу або погодження підняття дротів",
        if reasons.is_empty() { "немає".into() } else { reasons.join("; ") }
    ))
}

/// Висота споруди чи дротів над ділянкою невідома.
fn unknown_clearance(a: &ot_maps::RoadAttrs) -> bool {
    (a.max_height_m.is_none() && (a.under_structure || a.tunnel || a.overhead.is_some()))
        || (a.power_line_crossing && a.power_line_height_m.is_none())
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
    pub fn new(
        roads: &'a RoadNetwork,
        hazards: &'a HazardIndex,
        dem: Option<&'a dyn ElevationModel>,
    ) -> Self {
        Self {
            roads,
            hazards,
            dem,
            terrain: None,
        }
    }

    /// Підключити карту місцевості (покрив землі, вода, рови з OSM).
    pub fn with_terrain(mut self, t: &'a Terrain) -> Self {
        self.terrain = Some(t);
        self
    }

    fn eval_edge(
        &self,
        ei: usize,
        c: &Convoy,
        o: &RoutingOptions,
        rs: Option<&Roadside>,
    ) -> EdgeEval {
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
        if a.hgv_forbidden {
            blocked.push(BlockReason::Access);
        }
        let unknown_clearance = unknown_clearance(a);
        if unknown_clearance && o.block_unknown_clearance {
            blocked.push(BlockReason::UnknownClearance);
        }
        let grade = self.dem.and_then(|d| d.max_grade_pct(&e.geometry, 50.0));
        let dsm = self.dem.is_some_and(|d| d.is_surface_model());
        let steep = grade.is_some_and(|g| g > o.max_grade_pct);
        if steep && (!dsm || o.dsm_grade_blocks) {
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
        let (mut canopy, mut soft_shoulder, mut flood, mut forest_tight, mut field_unpaved) =
            (None, 0.0, 0.0, 0.0, false);
        let mut changed = None;
        let mut extra_m = 0.0;
        if let Some(r) = rs.filter(|r| r.samples > 0) {
            // крони над дорогою: на 10 м вісь дороги в лісі видно як «ліс», коли крони змикаються
            if (r.canopy >= 0.3 || r.canopy_m >= 150.0)
                && !a.tunnel
                && !a.bridge
                && a.overhead.is_none()
                && a.max_height_m.is_none()
            {
                canopy = Some((r.canopy, r.canopy_m, r.canopy_at));
                extra_m += o.canopy_penalty_m;
                if o.block_unknown_clearance {
                    blocked.push(BlockReason::UnknownClearance);
                }
            }
            if r.changed_m >= 40.0 {
                if let Some((at, ch)) = &r.changed_at {
                    factor *= 1.1;
                    changed = Some((r.changed_m, *at, ch.clone()));
                }
            }
            if !a.paved && (r.centre_wet >= 0.2 || r.centre_wet_m >= 30.0 || r.ndmi_wet >= 0.3) {
                blocked.push(BlockReason::WetGround);
            }
            if !a.paved && r.field >= 0.5 {
                factor *= 1.3;
                field_unpaved = true;
            }
            if (r.centre_flood >= 0.2 || r.centre_flood_m >= 50.0) && !a.bridge {
                factor *= 1.2;
                flood = r.centre_flood_m;
            }
            if r.side_wet >= 0.3 || r.side_wet_m >= 100.0 {
                factor *= 1.05;
                soft_shoulder = r.side_wet_m;
            }
            if (r.forest_both >= 0.5 || r.forest_both_m >= 300.0)
                && (c.width_m >= 3.0 || c.height_m >= 4.0)
            {
                factor *= 1.1;
                forest_tight = r.forest_both_m;
            }
        }
        if a.urban {
            factor *= 1.3;
        }
        if let Some(g) = grade {
            // для DSM ухил обмежено, щоб один «стрибок» на краю лісу не робив ділянку безкінечно дорогою
            let g = if dsm { g.min(2.0 * o.max_grade_pct) } else { g };
            factor *= 1.0 + (g / o.max_grade_pct).powi(2) * 0.5;
        }
        EdgeEval {
            blocked,
            factor,
            extra_m: extra_m
                + if unknown_clearance {
                    o.unknown_clearance_penalty_m
                } else {
                    0.0
                },
            unknown_clearance,
            warnings: hz.warnings,
            nearest_explosive_m: hz.nearest_explosive_m,
            grade,
            canopy,
            soft_shoulder,
            flood,
            forest_tight,
            field_unpaved,
            changed,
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
        if self.roads.nodes.is_empty() {
            return Err(Error::NotFound("дорожній граф порожній".into()));
        }
        let roadside = match self.terrain {
            Some(t) => Some(roadside::analyze(
                t,
                self.roads,
                c.width_m / 2.0 + o.roadside_offset_m,
                &o.offroad,
            )?),
            None => None,
        };
        let evals: Vec<EdgeEval> = (0..self.roads.edges.len())
            .map(|i| self.eval_edge(i, c, o, roadside.as_ref().map(|r| &r[i])))
            .collect();
        let mut excluded: BTreeMap<String, usize> = BTreeMap::new();
        for ev in &evals {
            for r in &ev.blocked {
                *excluded.entry(r.label_uk().to_string()).or_default() += 1;
            }
        }
        // прив'язка лише до вузлів, з яких (до яких) можна проїхати цим автопоїздом
        let mut can_leave = vec![false; self.roads.nodes.len()];
        let mut can_reach = vec![false; self.roads.nodes.len()];
        for (i, e) in self.roads.edges.iter().enumerate() {
            if evals[i].blocked.is_empty() {
                can_leave[e.from] = true;
                can_reach[e.to] = true;
            }
        }
        let nearest = |p: &LatLon, ok: &[bool]| {
            self.roads
                .nodes
                .iter()
                .enumerate()
                .filter(|(i, _)| ok[*i])
                .map(|(i, n)| (i, n.haversine_m(p)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
        };
        let (s, ds) = nearest(&from, &can_leave).ok_or_else(|| no_route(&excluded))?;
        let (t, dt) = nearest(&to, &can_reach).ok_or_else(|| no_route(&excluded))?;
        let frame = LocalFrame::new(from);
        let xy = |p: &LatLon| frame.to_xy(p);
        let n = self.roads.edges.len();
        let mut dist = vec![f64::INFINITY; n];
        let mut prev: Vec<Option<usize>> = vec![None; n];
        let mut heap = BinaryHeap::new();
        for &ei in &self.roads.out[s] {
            if evals[ei].blocked.is_empty() {
                let cost = self.roads.edges[ei].length_m * evals[ei].factor + evals[ei].extra_m;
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
                    + evals[ni].extra_m
                    + o.turn_penalty_m * (defl / 90.0).powi(2);
                if nc < dist[ni] {
                    dist[ni] = nc;
                    prev[ni] = Some(edge);
                    heap.push(State { cost: nc, edge: ni });
                }
            }
        }
        let Some(end) = best_end else {
            return Err(no_route(&excluded));
        };
        let mut chain = vec![end];
        while let Some(p) = prev[*chain.last().expect("непорожній")] {
            chain.push(p);
        }
        chain.reverse();

        let mut polyline = Vec::new();
        let mut legs: Vec<RouteLeg> = Vec::new();
        let mut structures: Vec<StructureOnRoute> = Vec::new();
        let mut regions: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut nearest: Option<f64> = None;
        let mut max_grade: Option<f64> = None;
        let mut urban = false;
        let mut hours = 0.0;
        let mut data_sources: Vec<String> = Vec::new();
        let mut unknown = 0usize;
        let mut dsm_steep = 0usize;
        let mut tr = TerrainReport::default();
        let mut canopy_run: Option<(usize, f32)> = None;
        let mut changed_run: Option<(usize, f32)> = None;
        let mut changed_start = from;
        let mut canopy_start = from;
        let dsm = self.dem.is_some_and(|d| d.is_surface_model());
        let need = c.height_m + o.height_margin_m;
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
            if !data_sources.contains(&a.source) {
                data_sources.push(a.source.clone());
            }
            let mid = e.geometry[e.geometry.len() / 2];
            if ev.unknown_clearance {
                unknown += 1;
            }
            if dsm && ev.grade.is_some_and(|g| g > o.max_grade_pct) {
                dsm_steep += 1;
            }
            let km = e.length_m / 1000.0;
            tr.soft_shoulder_km += ev.soft_shoulder as f64 / 1000.0;
            tr.flood_km += ev.flood as f64 / 1000.0;
            tr.forest_tight_km += ev.forest_tight as f64 / 1000.0;
            tr.unpaved_field_km += km * ev.field_unpaved as u8 as f64;
            match &ev.changed {
                Some((metres, at, ch)) => {
                    let total = match changed_run {
                        Some((i, m))
                            if structures.len() == i + 1 && structures[i].road == a.name =>
                        {
                            structures.pop();
                            m + metres
                        }
                        _ => {
                            tr.changed_sections += 1;
                            changed_start = *at;
                            *metres
                        }
                    };
                    structures.push(StructureOnRoute {
                        kind: CHANGED.into(),
                        road: a.name.clone(),
                        location: changed_start,
                        detail: format!(
                            "на ≈{total:.0} м на дорозі чи обабіч: {}; дорогу, узбіччя й міст могло пошкодити — огляд перед рейсом",
                            ch.describe()
                        ),
                    });
                    changed_run = Some((structures.len() - 1, total));
                }
                None => changed_run = None,
            }
            match ev.canopy {
                Some((_, metres, at)) => {
                    // суміжні ділянки під кронами на тій самій дорозі — один запис
                    let total = match canopy_run {
                        Some((i, m))
                            if structures.len() == i + 1 && structures[i].road == a.name =>
                        {
                            structures.pop();
                            m + metres
                        }
                        _ => {
                            tr.canopy_sections += 1;
                            canopy_start = at.unwrap_or(mid);
                            metres
                        }
                    };
                    structures.push(StructureOnRoute {
                        kind: ot_maps::roads::CANOPY.into(),
                        road: a.name.clone(),
                        location: canopy_start,
                        detail: format!(
                            "за супутниковою картою ESA WorldCover крони змикаються над дорогою на ≈{total:.0} м; висоти гілок з космосу не видно — зупинитися й заміряти лідаром, потрібно щонайменше {need:.2} м; обрізку гілок погодити з власником дороги"
                        ),
                    });
                    canopy_run = Some((structures.len() - 1, total));
                }
                None => canopy_run = None,
            }
            if let Some(kind) = &a.overhead {
                tr.overhead_sections += 1;
                let net = kind.contains("сітка");
                let detail = match a.max_height_m {
                    Some(h) => format!(
                        "виміряна висота {h:.2} м, запас {:.2} м; перед проїздом заміряти лідаром ще раз — сітка провисає",
                        h - c.height_m
                    ),
                    None => format!(
                        "висота невідома — СТОП перед ділянкою, заміряти лідаром; потрібно щонайменше {need:.2} м"
                    ),
                };
                structures.push(StructureOnRoute {
                    kind: kind.clone(),
                    road: a.name.clone(),
                    location: mid,
                    detail: if net {
                        format!("{detail}; піднімати чи знімати сітку можуть лише ті, хто її встановив, — погодити заздалегідь")
                    } else {
                        detail
                    },
                });
            }
            if a.under_structure && a.max_height_m.is_none() {
                structures.push(StructureOnRoute {
                    kind: "проїзд під мостом / шляхопроводом".into(),
                    road: a.name.clone(),
                    location: mid,
                    detail: format!(
                        "висота в карті не вказана — зупинитися й заміряти лідаром; потрібно щонайменше {need:.2} м"
                    ),
                });
            }
            if a.tunnel && a.max_height_m.is_none() {
                structures.push(StructureOnRoute {
                    kind: "тунель / накриття".into(),
                    road: a.name.clone(),
                    location: mid,
                    detail: format!(
                        "висота в карті не вказана — заміряти; потрібно щонайменше {need:.2} м"
                    ),
                });
            }
            if a.power_line_crossing && a.power_line_height_m.is_none() {
                structures.push(StructureOnRoute {
                    kind: "ЛЕП / контактна мережа".into(),
                    road: a.name.clone(),
                    location: mid,
                    detail: format!(
                        "висота дротів у карті не вказана — заміряти лідаром перед проїздом; потрібно щонайменше {need:.2} м"
                    ),
                });
            }
            if a.bridge {
                let detail = format!(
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
            } else if let (Some(h), None) = (a.max_height_m, &a.overhead) {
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
        if unknown > 0 {
            warnings.push(format!(
                "На маршруті {unknown} ділянок під спорудами, дротами чи сітками, висота яких у карті невідома: перед кожною зупинка й замір лідаром (СТОП, якщо менше {need:.2} м), висоти уточнити у власників"
            ));
        }
        if dsm_steep > 0 {
            warnings.push(format!(
                "Ухил узято з моделі поверхні (Copernicus DSM, з будинками й деревами): {dsm_steep} ділянок маршруту крутіші за {:.0} % лише за цією моделлю — це може бути край лісу чи забудови; перевірте ці місця на місці",
                o.max_grade_pct
            ));
        }
        let mut attribution = Vec::new();
        let mut access = Vec::new();
        let terrain = match self.terrain {
            Some(terr) => {
                if tr.canopy_sections > 0 {
                    warnings.push(format!(
                        "{} ділянок, де за супутниковою картою крони дерев змикаються над дорогою: перед кожною замір висоти лідаром; низькі гілки з космосу не видно, модель рельєфу Copernicus показує лише верх крон",
                        tr.canopy_sections
                    ));
                }
                if tr.changed_sections > 0 {
                    let dates: Vec<String> = terr
                        .change_meta
                        .iter()
                        .map(|m| m.after.date.clone())
                        .collect();
                    warnings.push(format!(
                        "{} ділянок, де за свіжими знімками Sentinel-2 ({}) місцевість на дорозі чи обабіч змінилася після 2021 року (вирубка, пожежа, знищена рослинність, нова чи зникла вода): перевірити, могло змінитися",
                        tr.changed_sections,
                        dates.join(", ")
                    ));
                }
                if tr.overhead_sections > 0 {
                    warnings.push(format!(
                        "{} ділянок під антидроновими сітками чи іншими позначеними нависаннями: замір лідаром перед кожною",
                        tr.overhead_sections
                    ));
                }
                if tr.soft_shoulder_km > 0.05 {
                    warnings.push(format!(
                        "{:.1} км, де обабіч дороги вода, болото чи заплава: узбіччя м'яке — не з'їжджати, не ставати на узбіччя, розминатися лише на твердому покритті",
                        tr.soft_shoulder_km
                    ));
                }
                if tr.flood_km > 0.05 {
                    warnings.push(format!(
                        "{:.1} км дороги бували під водою (JRC, 1984–2021): навесні й після злив перевірити, чи не затоплено",
                        tr.flood_km
                    ));
                }
                if tr.forest_tight_km > 0.05 {
                    warnings.push(format!(
                        "{:.1} км лісом упритул з обох боків: гілки на висоті й ширині габариту, немає де розминутися",
                        tr.forest_tight_km
                    ));
                }
                if tr.unpaved_field_km > 0.05 {
                    warnings.push(format!(
                        "{:.1} км ґрунтовкою через поле чи луки: лише в суху погоду або мороз",
                        tr.unpaved_field_km
                    ));
                }
                warnings.push("Антидронові сітки з космосу зазвичай не видно, а в OpenStreetMap їх майже немає: додавайте відомі сітки позначками (--overhead-marks) і стежте за лідаром".into());
                for (dist, site, road_pt, label) in [
                    (
                        ds,
                        from,
                        self.roads.nodes[s],
                        "від місця відправлення до дороги",
                    ),
                    (
                        dt,
                        to,
                        self.roads.nodes[t],
                        "від дороги до місця призначення",
                    ),
                ] {
                    if dist <= o.access_threshold_m {
                        continue;
                    }
                    let (a, b) = if label.starts_with("від місця") {
                        (site, road_pt)
                    } else {
                        (road_pt, site)
                    };
                    match offroad::plan_access(terr, self.dem, self.hazards, a, b, c, o, label) {
                        Ok(p) => access.push(p),
                        Err(e) => warnings.push(format!("Під'їзд {label}: {e}")),
                    }
                }
                let far =
                    (ds > o.access_threshold_m) as usize + (dt > o.access_threshold_m) as usize;
                if far > 0 && access.len() == far {
                    // під'їзд описано окремо — загальне «перевірте вручну» вже не потрібне
                    warnings.retain(|w| !w.starts_with("Початок або кінець далеко від дороги"));
                }
                attribution.extend(terr.attribution());
                tr.sources = terr.describe();
                tr.limits = LIMITS_UK.iter().map(|s| s.to_string()).collect();
                tr.soft_shoulder_km = (tr.soft_shoulder_km * 10.0).round() / 10.0;
                tr.flood_km = (tr.flood_km * 10.0).round() / 10.0;
                tr.forest_tight_km = (tr.forest_tight_km * 10.0).round() / 10.0;
                tr.unpaved_field_km = (tr.unpaved_field_km * 10.0).round() / 10.0;
                Some(tr)
            }
            None => None,
        };
        if data_sources.iter().any(|s| s == "OpenStreetMap") {
            attribution.push(ot_maps::attribution::OSM.to_string());
            warnings.push("Дані OpenStreetMap неповні: обмеження висоти, маси й ширини треба підтвердити на місці й у власників доріг".into());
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
            data_sources,
            attribution,
            terrain,
            access,
            edges: chain,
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

    #[test]
    fn unknown_clearance_is_avoided_and_flagged() {
        // пряма — під мостом без висоти в карті; об'їзна довша, але габарити відомі
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Під мостом","under_structure":true,"source":"OpenStreetMap"},"geometry":{"type":"LineString","coordinates":[[30.00,50.00],[30.10,50.00]]}},
          {"type":"Feature","properties":{"name":"Об'їзна","source":"OpenStreetMap"},"geometry":{"type":"LineString","coordinates":[[30.00,50.00],[30.05,50.01],[30.10,50.00]]}},
          {"type":"Feature","properties":{"name":"Без вантажівок","hgv_forbidden":true,"source":"OpenStreetMap"},"geometry":{"type":"LineString","coordinates":[[30.00,50.00],[30.05,49.999],[30.10,50.00]]}}
        ]}"#;
        let roads = RoadNetwork::from_features(&parse(t).unwrap().0);
        let hz = HazardIndex::empty(LatLon::new(50.0, 30.0));
        let p = Planner::new(&roads, &hz, None);
        let (a, b) = (LatLon::new(50.0, 30.0), LatLon::new(50.0, 30.10));
        let r = p
            .plan(a, b, &convoy(4.3), &RoutingOptions::default())
            .unwrap();
        assert!(r.legs.iter().all(|l| l.road == "Об'їзна"), "{:?}", r.legs);
        assert!(r.excluded.keys().any(|k| k.contains("вантажівок")));
        assert!(r.attribution.iter().any(|a| a.contains("OpenStreetMap")));
        // якщо іншої дороги немає — їде під мостом, але з позначкою «заміряти»
        let only = RoadNetwork::from_features(&parse(t).unwrap().0[..1]);
        let p2 = Planner::new(&only, &hz, None);
        let r2 = p2
            .plan(a, b, &convoy(4.3), &RoutingOptions::default())
            .unwrap();
        assert!(r2
            .structures
            .iter()
            .any(|s| s.kind.contains("під мостом") && s.detail.contains("заміряти")));
        assert!(r2.warnings.iter().any(|w| w.contains("невідома")));
        // а з суворим режимом — маршруту немає
        let strict = RoutingOptions {
            block_unknown_clearance: true,
            ..Default::default()
        };
        assert!(p2.plan(a, b, &convoy(4.3), &strict).is_err());
    }

    #[test]
    fn grade_from_real_copernicus_excerpt() {
        // справжня вирізка рельєфу Києва (правий берег Дніпра)
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ot-maps/tests/fixtures/copernicus_kyiv_excerpt.tif");
        let dem = ot_maps::Dem::load(&path).unwrap();
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Схил"},"geometry":{"type":"LineString","coordinates":[[30.505,50.465],[30.535,50.44]]}}
        ]}"#;
        let roads = RoadNetwork::from_features(&parse(t).unwrap().0);
        let hz = HazardIndex::empty(LatLon::new(50.45, 30.52));
        let p = Planner::new(&roads, &hz, Some(&dem));
        let r = p
            .plan(
                LatLon::new(50.465, 30.505),
                LatLon::new(50.44, 30.535),
                &convoy(4.0),
                &RoutingOptions {
                    max_grade_pct: 30.0,
                    ..Default::default()
                },
            )
            .unwrap();
        let g = r.max_grade_pct.unwrap();
        assert!(g > 2.0, "{g}");
        // Copernicus — модель поверхні: крутий ухил за замовчуванням лише попередження…
        let (a, b) = (LatLon::new(50.465, 30.505), LatLon::new(50.44, 30.535));
        let soft = RoutingOptions {
            max_grade_pct: 1.0,
            ..Default::default()
        };
        let r = p.plan(a, b, &convoy(4.0), &soft).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("моделі поверхні")));
        // …а з dsm_grade_blocks ділянка непрохідна
        let strict = RoutingOptions {
            max_grade_pct: 1.0,
            dsm_grade_blocks: true,
            ..Default::default()
        };
        assert!(p.plan(a, b, &convoy(4.0), &strict).is_err());
    }

    #[test]
    fn route_on_imported_osm_fixture() {
        // імпорт OSM (вигаданий фрагмент) → граф → маршрут з областями, переїздом і ЛЕП
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ot-maps/tests/fixtures/mini.osm.pbf");
        let opts = ot_maps::osm::ImportOptions::new(ot_maps::BBox {
            south: 50.0,
            west: 30.0,
            north: 50.2,
            east: 30.2,
        });
        let imp = ot_maps::osm::import_file(&path, &opts).unwrap();
        let text = serde_json::to_string(&imp.roads_geojson()).unwrap();
        let roads = RoadNetwork::from_features(&parse(&text).unwrap().0);
        let hz = HazardIndex::empty(LatLon::new(50.1, 30.0));
        let p = Planner::new(&roads, &hz, None);
        // із заходу (Тестова область) на північ через переїзд і під ЛЕП (Інша область)
        let r = p
            .plan(
                LatLon::new(50.10, 30.01),
                LatLon::new(50.15, 30.08),
                &convoy(4.3),
                &RoutingOptions::default(),
            )
            .unwrap();
        assert!(r.structures.iter().any(|s| s.kind == "залізничний переїзд"));
        assert!(r
            .structures
            .iter()
            .any(|s| s.kind == "ЛЕП / контактна мережа" && s.detail.contains("заміряти")));
        assert_eq!(r.data_sources, vec!["OpenStreetMap".to_string()]);
        let f = r.route_facts();
        assert_eq!(f.regions.len(), 2, "{:?}", f.regions);
        assert!(f.rail_crossings >= 1 && f.power_lines >= 1);
        // під обмежувачем 3,8 м поїзд 4,3 м не поїде: дорога 104 виключена
        let r2 = p.plan(
            LatLon::new(50.10, 30.12),
            LatLon::new(50.14, 30.12),
            &convoy(4.3),
            &RoutingOptions::default(),
        );
        match r2 {
            Ok(plan) => assert!(plan.legs.iter().all(|l| !l.road.contains("обмежувачем"))),
            Err(e) => assert!(e.to_string().contains("низька споруда"), "{e}"),
        }
    }

    /// Справжні вирізки ESA WorldCover і JRC (заплава Ірпеня, 50.42–50.44° пн. ш., 30.22–30.25° сх. д.).
    fn terrain_fixture(tag: &str) -> (std::path::PathBuf, Terrain) {
        let src =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ot-maps/tests/fixtures");
        let dir =
            std::env::temp_dir().join(format!("ot_route_terrain_{}_{tag}", std::process::id()));
        for (from, to) in [
            ("worldcover_irpin_excerpt.tif", "landcover/worldcover.tif"),
            ("gsw_occurrence_irpin_excerpt.tif", "water/occurrence.tif"),
            ("gsw_seasonality_irpin_excerpt.tif", "water/seasonality.tif"),
        ] {
            let d = dir.join(to);
            std::fs::create_dir_all(d.parent().unwrap()).unwrap();
            std::fs::copy(src.join(from), d).unwrap();
        }
        let t = Terrain::load_dir(&dir, None).unwrap();
        (dir, t)
    }

    fn light_convoy(height: f64) -> Convoy {
        let mut c = convoy(height);
        c.gross_mass_t = 18.0;
        c.axles[0].load_t = 18.0;
        c
    }

    #[test]
    fn canopy_wet_tracks_and_overhead_nets() {
        let (dir, terrain) = terrain_fixture("canopy");
        // дорога з лук у суцільний ліс (схід вирізки), ґрунтовка через воду на півдні
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Лісова"},"geometry":{"type":"LineString","coordinates":[[30.229,50.438],[30.249,50.438]]}},
          {"type":"Feature","properties":{"name":"Через воду","surface":"dirt"},"geometry":{"type":"LineString","coordinates":[[30.2355,50.4235],[30.2395,50.4235]]}}
        ]}"#;
        let roads = RoadNetwork::from_features(&parse(t).unwrap().0);
        let hz = HazardIndex::empty(LatLon::new(50.43, 30.23));
        let p = Planner::new(&roads, &hz, None).with_terrain(&terrain);
        let o = RoutingOptions::default();
        let (a, b) = (LatLon::new(50.438, 30.229), LatLon::new(50.438, 30.249));
        let r = p.plan(a, b, &light_convoy(4.3), &o).unwrap();
        assert!(
            r.structures
                .iter()
                .any(|s| s.kind == ot_maps::roads::CANOPY && s.detail.contains("лідаром")),
            "{:?}",
            r.structures
        );
        let tr = r.terrain.as_ref().unwrap();
        assert!(tr.canopy_sections >= 1 && !tr.limits.is_empty());
        assert!(r.warnings.iter().any(|w| w.contains("сітки з космосу")));
        assert!(r.attribution.iter().any(|a| a.contains("WorldCover")));
        // суворий режим: крони з невідомою висотою — не їдемо
        let strict = RoutingOptions {
            block_unknown_clearance: true,
            ..Default::default()
        };
        assert!(p.plan(a, b, &light_convoy(4.3), &strict).is_err());
        // ґрунтовка по воді: виключена навіть для легкого поїзда
        let only_wet = RoadNetwork::from_features(&parse(t).unwrap().0[1..]);
        let pw = Planner::new(&only_wet, &hz, None).with_terrain(&terrain);
        let err = pw
            .plan(
                LatLon::new(50.4235, 30.2355),
                LatLon::new(50.4235, 30.2395),
                &light_convoy(3.0),
                &o,
            )
            .unwrap_err();
        assert!(err.to_string().contains("болото"), "{err}");

        // позначка: сітка над Лісовою з виміряною висотою 4,0 м — поїзд 4,3 м не проходить, 3,8 м — так
        let marks = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"kind":"сітка","height_m":4.0},"geometry":{"type":"LineString","coordinates":[[30.229,50.438],[30.249,50.438]]}}
        ]}"#;
        let mut roads2 = roads.clone();
        assert!(roads2.apply_overhead_marks(&parse(marks).unwrap().0, 15.0) >= 2);
        let p2 = Planner::new(&roads2, &hz, None).with_terrain(&terrain);
        assert!(p2.plan(a, b, &light_convoy(4.3), &o).is_err());
        let ok = p2.plan(a, b, &light_convoy(3.8), &o).unwrap();
        assert!(ok
            .structures
            .iter()
            .any(|s| s.kind.contains("сітка") && s.detail.contains("заміряти")));
        // крони не дублюються там, де вже є позначка
        assert!(ok
            .structures
            .iter()
            .all(|s| s.kind != ot_maps::roads::CANOPY));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn offroad_access_through_meadow_avoids_ditch_forest_and_mines() {
        let (dir, mut terrain) = terrain_fixture("access");
        let hz0 = HazardIndex::empty(LatLon::new(50.43, 30.23));
        let road_end = LatLon::new(50.4385, 30.2315);
        let site = LatLon::new(50.4352, 30.2365); // луки
        let o = RoutingOptions::default();
        let c = light_convoy(4.0);
        let free =
            offroad::plan_access(&terrain, None, &hz0, road_end, site, &c, &o, "тест").unwrap();
        assert!(
            free.length_m > 400.0 && free.length_m < 1500.0,
            "{}",
            free.length_m
        );
        assert!(
            free.by_terrain.keys().any(|k| k.contains("луки")),
            "{:?}",
            free.by_terrain
        );
        assert!(!free
            .by_terrain
            .keys()
            .any(|k| k.contains("ліс") || k.contains("вода")));
        assert!(free.conditions.iter().any(|c| c.contains("згода власника")));
        assert!(free.warnings.iter().any(|w| w.contains("не виявляє мін")));
        assert!(free.warnings.iter().any(|w| w.contains("2021")));
        // рів з OSM поперек прямої дороги: під'їзд обходить його, не перетинає
        let ditch = vec![LatLon::new(50.4396, 30.2340), LatLon::new(50.4342, 30.2340)];
        terrain.obstacles.push(ot_maps::terrain::Obstacle {
            kind: "рів / канава".into(),
            source: "тест".into(),
            parts: vec![ditch.clone()],
            area: false,
        });
        let around =
            offroad::plan_access(&terrain, None, &hz0, road_end, site, &c, &o, "тест").unwrap();
        assert!(
            around.length_m > free.length_m + 50.0,
            "{} vs {}",
            around.length_m,
            free.length_m
        );
        let fr = LocalFrame::new(road_end);
        let d: Vec<_> = ditch.iter().map(|p| fr.to_xy(p)).collect();
        for w in around.polyline.windows(2) {
            assert!(!ot_core::geo::segments_intersect(
                fr.to_xy(&w[0]),
                fr.to_xy(&w[1]),
                d[0],
                d[1]
            ));
        }
        // мінна зона на прямій — обходиться повністю
        let ring = vec![
            LatLon::new(50.4358, 30.2325),
            LatLon::new(50.4358, 30.2345),
            LatLon::new(50.4374, 30.2345),
            LatLon::new(50.4374, 30.2325),
            LatLon::new(50.4358, 30.2325),
        ];
        let z = HazardZone {
            id: "тест-зона".into(),
            kind: HazardKind::MineSuspected,
            rings: vec![ring.clone()],
            source: "тест".into(),
            source_date: Some("2026-12-20".into()),
            note: String::new(),
        };
        let hz = HazardIndex::new(vec![z], Policy::default(), road_end);
        terrain.obstacles.clear();
        let safe =
            offroad::plan_access(&terrain, None, &hz, road_end, site, &c, &o, "тест").unwrap();
        let check = HazardIndex::new(hz.zones.clone(), Policy::default(), road_end);
        assert!(check
            .evaluate_polyline(&safe.polyline)
            .blocked_by
            .is_empty());
        // майданчик посеред лісу: під'їзду немає, і сказано чому
        let in_forest = LatLon::new(50.4300, 30.2470);
        let err = offroad::plan_access(&terrain, None, &hz0, road_end, in_forest, &c, &o, "тест")
            .unwrap_err();
        assert!(err.to_string().contains("ліс"), "{err}");
        // важкий поїзд: потрібні плити під колеса
        let heavy = offroad::plan_access(
            &terrain,
            None,
            &hz0,
            road_end,
            site,
            &convoy(4.0),
            &o,
            "тест",
        )
        .unwrap();
        assert!(heavy.conditions.iter().any(|c| c.contains("плити")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn planner_adds_access_when_site_is_off_road() {
        let (dir, terrain) = terrain_fixture("planner");
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Польова"},"geometry":{"type":"LineString","coordinates":[[30.2240,50.4390],[30.2315,50.4385]]}}
        ]}"#;
        let roads = RoadNetwork::from_features(&parse(t).unwrap().0);
        let hz = HazardIndex::empty(LatLon::new(50.43, 30.23));
        let p = Planner::new(&roads, &hz, None).with_terrain(&terrain);
        let r = p
            .plan(
                LatLon::new(50.4390, 30.2240),
                LatLon::new(50.4352, 30.2365),
                &light_convoy(4.0),
                &RoutingOptions::default(),
            )
            .unwrap();
        assert_eq!(r.access.len(), 1, "{:?}", r.warnings);
        assert!(r.access[0].label.contains("місця призначення"));
        // без карти місцевості — лише попередження, як і раніше
        let p0 = Planner::new(&roads, &hz, None);
        let r0 = p0
            .plan(
                LatLon::new(50.4390, 30.2240),
                LatLon::new(50.4352, 30.2365),
                &light_convoy(4.0),
                &RoutingOptions::default(),
            )
            .unwrap();
        assert!(r0.access.is_empty() && r0.terrain.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn changes_after_2021_are_flagged_with_date() {
        let (dir, _) = terrain_fixture("changes");
        // вигадана зміна (як після `oversize maps changes`): знищена рослинність уздовж дороги
        // і на прямому шляху до майданчика; сітка 0,0005° у градусах
        std::fs::create_dir_all(dir.join("changes")).unwrap();
        let mut rows = Vec::new();
        for r in 0..20 {
            let lat = 50.44 - (r as f64 + 0.5) * 0.0005;
            let row: Vec<&str> = (0..40)
                .map(|c| {
                    let lon = 30.22 + (c as f64 + 0.5) * 0.0005;
                    if (30.2255..30.2300).contains(&lon) && (50.4375..50.4395).contains(&lat) {
                        "20"
                    } else {
                        "1"
                    }
                })
                .collect();
            rows.push(row.join(" "));
        }
        std::fs::write(
            dir.join("changes/test.asc"),
            format!(
                "ncols 40\nnrows 20\nxllcorner 30.22\nyllcorner 50.43\ncellsize 0.0005\nNODATA_value 0\n{}\n",
                rows.join("\n")
            ),
        )
        .unwrap();
        let scene = |id: &str, date: &str| serde_json::json!({"id": id, "date": date, "cloud_pct": 0.0, "scale": 0.0001, "offset": 0.0});
        std::fs::write(
            dir.join("changes/test.json"),
            serde_json::json!({
                "tile": "тест", "before": scene("A", "2021-08-15"), "after": scene("B", "2025-08-31"),
                "thresholds": ot_maps::changes::Thresholds::default(), "counts": {}, "unknown_cells": 0,
                "attribution": [ot_maps::changes::sentinel_attribution("2021-08-15", "2025-08-31")]
            })
            .to_string(),
        )
        .unwrap();
        let terrain = Terrain::load_dir(&dir, None).unwrap();
        assert_eq!(terrain.change_meta.len(), 1);
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Польова"},"geometry":{"type":"LineString","coordinates":[[30.2240,50.4390],[30.2315,50.4385]]}}
        ]}"#;
        let roads = RoadNetwork::from_features(&parse(t).unwrap().0);
        let hz = HazardIndex::empty(LatLon::new(50.43, 30.23));
        let p = Planner::new(&roads, &hz, None).with_terrain(&terrain);
        let r = p
            .plan(
                LatLon::new(50.4390, 30.2240),
                LatLon::new(50.4385, 30.2315),
                &light_convoy(4.0),
                &RoutingOptions::default(),
            )
            .unwrap();
        let st = r
            .structures
            .iter()
            .find(|s| s.kind == CHANGED)
            .expect("зміна на маршруті");
        assert!(
            st.detail.contains("2025-08-31") && st.detail.contains("могло змінитися"),
            "{}",
            st.detail
        );
        assert!(r
            .warnings
            .iter()
            .any(|w| w.contains("Sentinel-2 (2025-08-31)")));
        assert!(r
            .attribution
            .iter()
            .any(|a| a.contains("Copernicus Sentinel data (2021, 2025)")));
        assert_eq!(r.terrain.as_ref().unwrap().changed_sections, 1);
        // під'їзд з дороги не йде через змінену ділянку
        let c = light_convoy(4.0);
        let o = RoutingOptions::default();
        let from = LatLon::new(50.4385, 30.2250);
        let to = LatLon::new(50.4352, 30.2365);
        let acc = offroad::plan_access(&terrain, None, &hz, from, to, &c, &o, "тест");
        if let Ok(a) = acc {
            for p in &a.polyline[1..] {
                let cell = terrain.cell(p).unwrap();
                assert!(cell.change.is_none_or(|ch| !ch.kind.is_change()), "{p:?}");
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
