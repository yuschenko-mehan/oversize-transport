//! Мультимодальний план: дорога до точки перевантаження → залізниця чи вода (з можливими
//! перевантаженнями між ними й між коліями 1520/1435) → дорога до місця призначення.
//! Порівнюються варіанти «лише дорога», «з залізницею», «з водою» і найкращий змішаний.

use crate::overhead::{check_item, road_checks, OverheadAllowances, OverheadCheck, OverheadStatus};
use crate::rules::ModeRules;
use crate::vehicles::{rail_load, water_load, RailLoad, Vehicles, VesselLoading, WaterLoad};
use ot_core::{Cargo, CargoKind, Convoy, Error, LatLon, Result, Shipment};
use ot_hazards::HazardIndex;
use ot_maps::water::cemt_limits;
use ot_maps::{
    ElevationModel, GraphEdge, Mode, OverheadKind, RailAttrs, RailNetwork, RoadNetwork, Terminal,
    WaterAttrs, WaterNetwork,
};
use ot_publicist::PermitPlan;
use ot_routing::{Planner, RoutePlan, RoutingOptions};
use ot_rules::{Assessment, Facts, Jurisdiction, RouteFacts, TriggeredRequirement};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};

#[derive(Clone, Debug, Serialize)]
pub struct MultimodalOptions {
    pub allow: OverheadAllowances,
    /// Шукати точки перевантаження не далі, ніж стільки км по прямій від початку / кінця.
    pub max_terminal_km: f64,
    /// Скільки найближчих точок перевантаження брати біля початку й біля кінця.
    pub terminals_per_end: usize,
    /// Точка перевантаження прив'язується до колії чи причалу, якщо вони ближче за стільки метрів.
    pub terminal_snap_m: f64,
    /// Вага (у годинах) кожної невідомої висоти/споруди — лише для впорядкування варіантів.
    pub unknown_weight_h: f64,
    /// Вага кожного окремого погодження (підняття дротів, сітки, обрізка гілок) — лише для впорядкування.
    pub coordination_weight_h: f64,
}

impl Default for MultimodalOptions {
    fn default() -> Self {
        Self {
            allow: OverheadAllowances::default(),
            max_terminal_km: 150.0,
            terminals_per_end: 4,
            terminal_snap_m: 2_000.0,
            unknown_weight_h: 1.0,
            coordination_weight_h: 4.0,
        }
    }
}

pub struct MultimodalInput<'a> {
    pub shipment: &'a Shipment,
    pub roads: &'a RoadNetwork,
    pub rail: Option<&'a RailNetwork>,
    pub water: Option<&'a WaterNetwork>,
    pub terminals: &'a [Terminal],
    pub vehicles: &'a Vehicles,
    pub hazards: &'a HazardIndex,
    pub dem: Option<&'a dyn ElevationModel>,
    /// Дорожні правила країни (для дорожніх ділянок і плану дозволів).
    pub road_rules: &'a Jurisdiction,
    pub mode_rules: &'a ModeRules,
}

#[derive(Clone, Debug, Serialize)]
pub struct Leg {
    pub mode: Mode,
    /// Тягач з тралом, вагон чи судно.
    pub vehicle: String,
    pub from: String,
    pub to: String,
    pub length_km: f64,
    pub hours: f64,
    pub polyline: Vec<LatLon>,
    /// Назви доріг, ліній, водних шляхів по черзі.
    pub ways: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Transfer {
    pub terminal: String,
    pub from: String,
    pub to: String,
    pub method: String,
    pub hours: f64,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TransportOption {
    pub label: String,
    pub modes: Vec<Mode>,
    pub legs: Vec<Leg>,
    pub transfers: Vec<Transfer>,
    /// Порядок ділянок і перевантажень у дорозі.
    pub order: Vec<Part>,
    /// Рух + перевантаження + очікування подачі (припущення з правил).
    pub total_hours: f64,
    pub moving_hours: f64,
    pub handling_hours: f64,
    pub km_by_mode: BTreeMap<String, f64>,
    pub overhead: Vec<OverheadCheck>,
    pub risks: Vec<String>,
    pub unknowns: usize,
    pub coordinations: usize,
    pub flags: Vec<String>,
    pub permits: PermitPlan,
    /// Години + ваги невідомого й погоджень — чим менше, тим краще (лише для впорядкування).
    pub score: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Part {
    Leg(usize),
    Transfer(usize),
}

#[derive(Clone, Debug, Serialize)]
pub struct Comparison {
    pub shipment: String,
    pub from: LatLon,
    pub to: LatLon,
    pub options: Vec<TransportOption>,
    /// Індекс рекомендованого варіанта в `options`.
    pub recommended: Option<usize>,
    /// Що не вдалося і чому (варіант → причина).
    pub rejected: Vec<(String, String)>,
    /// Як вантаж стоїть на вагонах і суднах (для пояснення).
    pub rail_loads: Vec<RailLoad>,
    pub water_loads: Vec<WaterLoad>,
    pub assumptions: String,
    pub rules_status: Vec<String>,
    pub warnings: Vec<String>,
    pub attribution: Vec<String>,
}

// ---------- шари головного перевезення ----------

enum LayerKind {
    Rail(RailLoad),
    Water(WaterLoad),
}

struct Layer {
    kind: LayerKind,
    mode: Mode,
    name: String,
    /// Оцінка кожного ребра відповідної мережі: `Ok` — вартість, `Err` — причина виключення.
    eval: Vec<std::result::Result<EdgeCost, String>>,
    excluded: BTreeMap<String, usize>,
    offset: usize,
    nodes: usize,
}

#[derive(Clone, Debug, Default)]
struct EdgeCost {
    hours: f64,
    risk_h: f64,
    flags: Vec<&'static str>,
    overhead: Vec<OverheadCheck>,
    notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Road,
    Rail(u32),
    Water(VesselLoading),
}

impl End {
    fn label(&self) -> String {
        match self {
            End::Road => "автопоїзд".into(),
            End::Rail(g) => format!("залізниця {g} мм"),
            End::Water(VesselLoading::RoRo) => "судно (заїзд автопоїзда)".into(),
            End::Water(VesselLoading::Lifted) => "судно (вантаж на палубі)".into(),
        }
    }
    fn mode(&self) -> Mode {
        match self {
            End::Road => Mode::Road,
            End::Rail(_) => Mode::Rail,
            End::Water(_) => Mode::Water,
        }
    }
}

fn drivable(c: &Cargo) -> bool {
    c.self_propelled
        || matches!(
            c.kind,
            CargoKind::Bulldozer
                | CargoKind::ConstructionMachinery
                | CargoKind::TruckCrane
                | CargoKind::TouringOffroadVehicle
        )
}

#[derive(Clone, Debug)]
struct TransferHow {
    method: String,
    hours: f64,
    notes: Vec<String>,
}

/// Чи можна перевантажити на терміналі й як.
fn transfer_how(
    t: &Terminal,
    a: End,
    b: End,
    cargo: &Cargo,
    convoy: &Convoy,
    rules: &ModeRules,
    water_draught: Option<f64>,
) -> Option<TransferHow> {
    if a == b || !t.has(a.mode()) || !t.has(b.mode()) {
        return None;
    }
    let default_gauge = rules.rail.as_ref().map(|r| r.gauge_mm);
    for e in [a, b] {
        if let End::Rail(g) = e {
            let ok = if t.gauges_mm.is_empty() {
                Some(g) == default_gauge
            } else {
                t.gauges_mm.contains(&g)
            };
            if !ok {
                return None;
            }
        }
        if let (End::Water(_), Some(d), Some(q)) = (e, water_draught, t.quay_max_draught_m) {
            if d > q {
                return None;
            }
        }
    }
    let asm = &rules.assumptions;
    let mut notes = Vec::new();
    if !t.verified {
        notes.push(format!(
            "обладнання «{}» не підтверджене власником — перевірити до планування",
            t.name
        ));
    }
    let crane = t
        .equipment
        .iter()
        .filter(|e| e.kind.is_crane())
        .filter(|e| e.capacity_t.is_none_or(|c| c >= cargo.mass_t))
        .max_by(|x, y| {
            x.capacity_t
                .unwrap_or(0.0)
                .total_cmp(&y.capacity_t.unwrap_or(0.0))
        });
    let ramp = |kinds: &[ot_maps::EquipmentKind], mass: f64| {
        t.equipment
            .iter()
            .find(|e| kinds.contains(&e.kind) && e.capacity_t.is_none_or(|c| c >= mass))
    };
    use ot_maps::EquipmentKind as K;
    let roro = matches!(a, End::Water(VesselLoading::RoRo))
        || matches!(b, End::Water(VesselLoading::RoRo));
    if roro {
        // автопоїзд заїжджає на судно чи з'їжджає з нього; з іншого боку може бути лише дорога
        if !matches!(
            (a, b),
            (End::Road, End::Water(_)) | (End::Water(_), End::Road)
        ) {
            return None;
        }
        let r = ramp(&[K::RoRoRamp], convoy.gross_mass_t)?;
        if r.capacity_t.is_none() {
            notes.push("допустиму масу на рампі ро-ро уточнити".into());
        }
        return Some(TransferHow {
            method: "заїзд автопоїзда по рампі ро-ро".into(),
            hours: asm.ramp_transfer_h,
            notes,
        });
    }
    let rail_involved = matches!(a, End::Rail(_)) || matches!(b, End::Rail(_));
    if rail_involved
        && drivable(cargo)
        && !matches!(a, End::Water(_))
        && !matches!(b, End::Water(_))
    {
        if let Some(r) = ramp(&[K::EndRamp, K::SideRamp], cargo.mass_t) {
            if r.capacity_t.is_none() {
                notes.push("допустиму масу на рампі уточнити".into());
            }
            notes.push("техніка має бути на ходу, заїзд з регулювальником".into());
            return Some(TransferHow {
                method: format!("своїм ходом по рампі ({})", r.kind.label_uk()),
                hours: asm.ramp_transfer_h,
                notes,
            });
        }
    }
    let c = crane?;
    match c.capacity_t {
        Some(cap) => notes.push(format!(
            "{} {cap:.0} т при масі вантажу {:.1} т — вантажопідйомність з урахуванням вильоту й стропів підтверджує оператор",
            c.kind.label_uk(),
            cargo.mass_t
        )),
        None => notes.push(format!(
            "вантажопідйомність крана невідома — підтвердити, що він підніме {:.1} т",
            cargo.mass_t
        )),
    }
    Some(TransferHow {
        method: c.kind.label_uk().to_string(),
        hours: asm.crane_transfer_h,
        notes,
    })
}

fn hazard_block(hz: &HazardIndex, g: &[LatLon], cost: &mut EdgeCost) -> Option<String> {
    let h = hz.evaluate_polyline(g);
    if !h.blocked_by.is_empty() {
        return Some("небезпечна зона (мінна небезпека чи закритий район)".into());
    }
    cost.notes.extend(h.warnings);
    None
}

fn eval_rail(
    e: &GraphEdge<RailAttrs>,
    load: &RailLoad,
    cargo: &Cargo,
    in_: &MultimodalInput,
    o: &MultimodalOptions,
) -> std::result::Result<EdgeCost, String> {
    let a = &e.attrs;
    let rules = in_.mode_rules;
    if a.gauge_mm.is_some_and(|g| g != load.gauge_mm) {
        return Err(format!("інша ширина колії (не {} мм)", load.gauge_mm));
    }
    if a.closed {
        return Err("лінія закрита для руху".into());
    }
    let mut c = EdgeCost {
        hours: e.length_m / 1000.0 / rules.assumptions.rail_speed_kmh.max(1.0),
        ..Default::default()
    };
    if let Some(r) = hazard_block(in_.hazards, &e.geometry, &mut c) {
        return Err(r);
    }
    if a.max_height_m.is_some_and(|h| load.top_m > h) {
        return Err("низька споруда над колією".into());
    }
    if a.max_width_m.is_some_and(|w| cargo.width_m > w) {
        return Err("вузька споруда (габарит наближення)".into());
    }
    if a.max_axle_t.is_some_and(|m| load.axle_t > m) {
        return Err("обмеження навантаження на вісь".into());
    }
    let out = load.within_gauge != Some(true);
    if a.electrified {
        c.flags.push("rail_electrified");
        let cw = rules.rail.as_ref().and_then(|r| r.contact_wire.as_ref());
        match (a.contact_wire_height_m, cw) {
            (Some(h), _) if load.top_m >= h => {
                return Err("вантаж вищий за контактний провід".into());
            }
            (Some(_), _) => {}
            (None, Some(cw)) => {
                let reduced = cw
                    .reduced_ac_m
                    .into_iter()
                    .chain(cw.reduced_dc_m)
                    .fold(cw.min_m, f64::min);
                if load.top_m >= cw.min_m {
                    return Err(format!(
                        "верх вантажу {:.2} м не нижчий за найменшу проєктну висоту контактного проводу {:.2} м, а фактична висота невідома",
                        load.top_m, cw.min_m
                    ));
                }
                if load.top_m >= reduced {
                    c.risk_h += o.unknown_weight_h;
                    c.notes.push(format!(
                        "{}: висота контактного проводу невідома, а верх вантажу {:.2} м вищий за знижену допустиму висоту проводу {reduced:.2} м — уточнити в енергослужбі",
                        a.name, load.top_m
                    ));
                }
            }
            (None, None) => {
                if load.upper_out {
                    c.risk_h += o.unknown_weight_h;
                    c.notes.push(format!(
                        "{}: висота контактного проводу невідома — уточнити",
                        a.name
                    ));
                }
            }
        }
    }
    if out && (a.tunnel || a.bridge) && a.max_height_m.is_none() {
        c.flags.push("rail_unknown_structures");
        c.risk_h += o.unknown_weight_h;
        c.notes.push(format!(
            "{}: {} без відомого габариту — уточнити в залізниці",
            a.name,
            if a.tunnel { "тунель" } else { "міст" }
        ));
    }
    for item in &a.overhead {
        let chk = check_item(
            Mode::Rail,
            &a.name,
            item,
            load.top_m,
            &o.allow,
            &rules.overhead,
        );
        match chk.status {
            OverheadStatus::Blocked => {
                return Err(format!(
                    "{} над колією нижче за вантаж",
                    item.kind.label_uk()
                ))
            }
            OverheadStatus::Measure => {
                c.risk_h += o.unknown_weight_h;
                if item.kind == OverheadKind::Bridge {
                    c.flags.push("rail_unknown_structures");
                } else {
                    c.flags.push("overhead_unknown");
                }
            }
            OverheadStatus::Lift => {
                c.risk_h += o.coordination_weight_h;
                c.flags.push("overhead_lift");
            }
            _ => {}
        }
        c.overhead.push(chk);
    }
    Ok(c)
}

fn eval_water(
    e: &GraphEdge<WaterAttrs>,
    load: &WaterLoad,
    in_: &MultimodalInput,
    o: &MultimodalOptions,
) -> std::result::Result<EdgeCost, String> {
    let a = &e.attrs;
    let rules = in_.mode_rules;
    if a.closed {
        return Err(format!(
            "ділянка закрита для судноплавства{}",
            a.closed_reason
                .as_ref()
                .map(|r| format!(": {r}"))
                .unwrap_or_default()
        ));
    }
    let mut c = EdgeCost {
        hours: e.length_m / 1000.0 / rules.assumptions.water_speed_kmh.max(1.0),
        ..Default::default()
    };
    if let Some(r) = hazard_block(in_.hazards, &e.geometry, &mut c) {
        return Err(r);
    }
    let cemt = a.cemt.as_deref().and_then(cemt_limits);
    match (a.max_draught_m, cemt) {
        (Some(d), _) if load.draught_m > d => return Err("мала глибина для осадки судна".into()),
        (Some(_), _) => {}
        (None, Some((_, _, d, _))) => {
            if load.draught_m > d {
                return Err(format!(
                    "осадка більша за клас водного шляху CEMT {}",
                    a.cemt.as_deref().unwrap_or("")
                ));
            }
            c.notes.push(format!(
                "{}: глибина оцінена за класом CEMT {} — уточнити гарантовану глибину на дату",
                a.name,
                a.cemt.as_deref().unwrap_or("")
            ));
        }
        (None, None) => {
            c.risk_h += o.unknown_weight_h;
            c.notes.push(format!(
                "{}: гарантована глибина невідома — уточнити",
                a.name
            ));
        }
    }
    if a.max_beam_m.is_some_and(|b| load.beam_m > b) {
        return Err("судно ширше за допустиме (шлюз, вузькість)".into());
    }
    if a.max_length_m.is_some_and(|l| load.length_m > l) {
        return Err("судно довше за камеру шлюзу".into());
    }
    let margin = rules
        .water
        .as_ref()
        .map(|w| w.bridge_safety_margin_m)
        .unwrap_or(0.0);
    let need = load.air_draught_m + margin;
    if a.max_air_draught_m.is_some_and(|h| need > h) {
        if a.movable_bridge {
            c.flags.push("water_movable_bridge");
        } else {
            return Err("низький міст над водним шляхом".into());
        }
    } else if a.movable_bridge {
        c.flags.push("water_movable_bridge");
    }
    if a.lock {
        c.flags.push("water_lock");
        c.hours += rules.assumptions.lock_passage_h;
        if let Some(n) = &a.lock_name {
            c.notes.push(format!("шлюз {n}"));
        }
    }
    for item in &a.overhead {
        let chk = check_item(Mode::Water, &a.name, item, need, &o.allow, &rules.overhead);
        match chk.status {
            OverheadStatus::Blocked => {
                return Err(format!(
                    "{} над водним шляхом нижче за судно з вантажем",
                    item.kind.label_uk()
                ))
            }
            OverheadStatus::Measure => {
                c.risk_h += o.unknown_weight_h;
                c.flags.push("overhead_unknown");
            }
            OverheadStatus::Lift => {
                c.risk_h += o.coordination_weight_h;
                c.flags.push("overhead_lift");
            }
            _ => {}
        }
        c.overhead.push(chk);
    }
    Ok(c)
}

// ---------- пошук ----------

#[derive(Clone, Copy, Debug)]
enum Step {
    Start {
        terminal: usize,
    },
    Edge {
        layer: usize,
        edge: usize,
        from: usize,
    },
    Transfer {
        terminal: usize,
        from: usize,
    },
    End {
        terminal: usize,
        from: usize,
    },
}

#[derive(PartialEq)]
struct St {
    cost: f64,
    id: usize,
}
impl Eq for St {}
impl Ord for St {
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.total_cmp(&self.cost).then(self.id.cmp(&o.id))
    }
}
impl PartialOrd for St {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

struct RoadLeg {
    plan: Option<RoutePlan>,
    hours: f64,
    risk_h: f64,
}

pub fn compare(
    in_: &MultimodalInput,
    from: LatLon,
    to: LatLon,
    o: &MultimodalOptions,
) -> Result<Comparison> {
    let s = in_.shipment;
    let cargo = &s.cargo;
    let convoy = &s.convoy;
    let rules = in_.mode_rules;
    let road_opts = RoutingOptions {
        allow_power_line_lift: o.allow.power_line_lift,
        ..RoutingOptions::from_limits(&in_.road_rules.limits)
    };
    let need_road = convoy.height_m + road_opts.height_margin_m;
    let planner = Planner::new(in_.roads, in_.hazards, in_.dem);
    let road = |a: LatLon, b: LatLon| -> Result<RoadLeg> {
        if a.haversine_m(&b) < 300.0 {
            return Ok(RoadLeg {
                plan: None,
                hours: 0.0,
                risk_h: 0.0,
            });
        }
        let p = planner.plan(a, b, convoy, &road_opts)?;
        let checks = road_checks(&p, in_.roads, need_road, &o.allow, &rules.overhead);
        let risk = checks
            .iter()
            .map(|c| match c.status {
                OverheadStatus::Measure => o.unknown_weight_h,
                OverheadStatus::Lift => o.coordination_weight_h,
                _ => 0.0,
            })
            .sum();
        Ok(RoadLeg {
            hours: p.est_hours,
            risk_h: risk,
            plan: Some(p),
        })
    };

    let mut rejected: Vec<(String, String)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut options: Vec<TransportOption> = Vec::new();

    // 1. лише дорога
    match road(from, to) {
        Ok(leg) => options.push(build_option(
            in_,
            o,
            "Лише дорога",
            vec![Piece::Road {
                leg: Box::new(leg),
                from: "початок".into(),
                to: "місце призначення".into(),
            }],
        )),
        Err(e) => {
            let mut why = e.to_string();
            if !o.allow.power_line_lift && why.contains("ЛЕП") {
                why.push_str(" (щоб порахувати варіант з тимчасовим підняттям дротів власником лінії, дозвольте це в налаштуваннях: --allow-power-line-lift)");
            }
            rejected.push(("Лише дорога".into(), why));
        }
    }

    // 2. вагони й судна з вантажем
    let gauge = rules.rail.as_ref().and_then(|r| r.loading_gauge.as_ref());
    let rail_loads: Vec<RailLoad> = in_
        .vehicles
        .wagons
        .iter()
        .map(|w| {
            // габарит навантаження з правил діє лише для своєї ширини колії
            let g = gauge.filter(|_| {
                rules
                    .rail
                    .as_ref()
                    .is_some_and(|r| r.gauge_mm == w.gauge_mm)
            });
            rail_load(cargo, w, g)
        })
        .collect();
    let mut water_loads: Vec<WaterLoad> = Vec::new();
    for v in &in_.vehicles.vessels {
        for l in [VesselLoading::RoRo, VesselLoading::Lifted] {
            water_loads.push(water_load(cargo, convoy, v, l));
        }
    }
    let mut layers: Vec<Layer> = Vec::new();
    if let Some(net) = in_.rail {
        // для кожної ширини колії — найкращий придатний вагон (у габариті, а далі найнижчий)
        let mut by_gauge: BTreeMap<u32, &RailLoad> = BTreeMap::new();
        for l in rail_loads.iter().filter(|l| l.feasible) {
            // спершу вагон, на якому вантаж у габариті, далі — з нижчим верхом вантажу
            let better = |a: &RailLoad, b: &RailLoad| {
                let (oa, ob) = (a.within_gauge != Some(true), b.within_gauge != Some(true));
                match (oa, ob) {
                    (false, true) => true,
                    (true, false) => false,
                    _ => a.top_m < b.top_m,
                }
            };
            match by_gauge.get(&l.gauge_mm) {
                Some(cur) if !better(l, cur) => {}
                _ => {
                    by_gauge.insert(l.gauge_mm, l);
                }
            }
        }
        if by_gauge.is_empty() && !in_.vehicles.wagons.is_empty() {
            rejected.push((
                "Залізниця".into(),
                "жоден вагон з переліку не бере цей вантаж (маса чи розміри)".into(),
            ));
        }
        for (_, l) in by_gauge {
            let eval: Vec<_> = net
                .edges
                .iter()
                .map(|e| eval_rail(e, l, cargo, in_, o))
                .collect();
            layers.push(Layer {
                kind: LayerKind::Rail(l.clone()),
                mode: Mode::Rail,
                name: format!("{} (колія {} мм)", l.wagon, l.gauge_mm),
                excluded: excluded_of(&eval),
                eval,
                offset: 0,
                nodes: net.nodes.len(),
            });
        }
    }
    if let Some(net) = in_.water {
        for loading in [VesselLoading::RoRo, VesselLoading::Lifted] {
            let best = water_loads
                .iter()
                .filter(|l| l.loading == loading && l.feasible)
                .min_by(|a, b| a.air_draught_m.total_cmp(&b.air_draught_m));
            if let Some(l) = best {
                let eval: Vec<_> = net.edges.iter().map(|e| eval_water(e, l, in_, o)).collect();
                layers.push(Layer {
                    kind: LayerKind::Water(l.clone()),
                    mode: Mode::Water,
                    name: format!(
                        "{} ({})",
                        l.vessel,
                        match loading {
                            VesselLoading::RoRo => "автопоїзд на палубі",
                            VesselLoading::Lifted => "вантаж краном на палубу",
                        }
                    ),
                    excluded: excluded_of(&eval),
                    eval,
                    offset: 0,
                    nodes: net.nodes.len(),
                });
            }
        }
        if !water_loads.is_empty() && !water_loads.iter().any(|l| l.feasible) {
            rejected.push((
                "Вода".into(),
                "жодне судно з переліку не бере цей вантаж (маса, осадка чи розміри)".into(),
            ));
        }
    }
    let mut total = 0;
    for l in &mut layers {
        l.offset = total;
        total += l.nodes;
    }
    let done = total;

    // 3. точки перевантаження біля початку й кінця
    let near = |p: LatLon| -> Vec<usize> {
        let mut v: Vec<(usize, f64)> = in_
            .terminals
            .iter()
            .enumerate()
            .filter(|(_, t)| t.has(Mode::Road) && (t.has(Mode::Rail) || t.has(Mode::Water)))
            .map(|(i, t)| (i, t.at.haversine_m(&p)))
            .filter(|(_, d)| *d <= o.max_terminal_km * 1000.0)
            .collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v.into_iter()
            .take(o.terminals_per_end)
            .map(|x| x.0)
            .collect()
    };
    let starts = near(from);
    let ends = near(to);
    let mut road_to: HashMap<usize, RoadLeg> = HashMap::new();
    let mut road_from: HashMap<usize, RoadLeg> = HashMap::new();
    let mut first_err: [Option<String>; 2] = [None, None];
    for &t in &starts {
        match road(from, in_.terminals[t].at) {
            Ok(l) => {
                road_to.insert(t, l);
            }
            Err(e) => {
                first_err[0].get_or_insert_with(|| format!("«{}»: {e}", in_.terminals[t].name));
            }
        }
    }
    for &t in &ends {
        match road(in_.terminals[t].at, to) {
            Ok(l) => {
                road_from.insert(t, l);
            }
            Err(e) => {
                first_err[1].get_or_insert_with(|| format!("«{}»: {e}", in_.terminals[t].name));
            }
        }
    }
    // попереджаємо, лише якщо з якогось боку дорогою не доїхати до жодної точки перевантаження
    if road_to.is_empty() && !starts.is_empty() {
        if let Some(e) = &first_err[0] {
            warnings.push(format!(
                "Від початку дорогою не доїхати до жодної точки перевантаження поблизу; наприклад, {e}"
            ));
        }
    }
    if road_from.is_empty() && !ends.is_empty() {
        if let Some(e) = &first_err[1] {
            warnings.push(format!(
                "Від жодної точки перевантаження біля кінця дорогою не доїхати до місця призначення; наприклад, {e}"
            ));
        }
    }
    // прив'язка терміналів до вузлів шарів
    let attach: Vec<Vec<Option<usize>>> = in_
        .terminals
        .iter()
        .map(|t| {
            layers
                .iter()
                .map(|l| {
                    if !t.has(l.mode) {
                        return None;
                    }
                    let (n, d) = match l.mode {
                        Mode::Rail => in_.rail?.nearest_node(&t.at)?,
                        _ => in_.water?.nearest_node(&t.at)?,
                    };
                    (d <= o.terminal_snap_m).then_some(n)
                })
                .collect()
        })
        .collect();

    let runs: Vec<(&str, BTreeSet<Mode>)> = vec![
        ("Через залізницю", [Mode::Rail].into()),
        ("Через воду", [Mode::Water].into()),
        (
            "Змішаний (залізниця й вода)",
            [Mode::Rail, Mode::Water].into(),
        ),
    ];
    let mut seen_paths: Vec<Vec<String>> = Vec::new();
    for (label, allowed) in runs {
        let on: Vec<bool> = layers.iter().map(|l| allowed.contains(&l.mode)).collect();
        if !on.iter().any(|x| *x) {
            continue;
        }
        let mut dist = vec![f64::INFINITY; total + 1];
        let mut prev: Vec<Option<Step>> = vec![None; total + 1];
        let mut heap = BinaryHeap::new();
        for (&t, rl) in &road_to {
            for (li, l) in layers.iter().enumerate() {
                let Some(n) = attach[t][li].filter(|_| on[li]) else {
                    continue;
                };
                let Some(how) = transfer_how(
                    &in_.terminals[t],
                    End::Road,
                    end_of(l),
                    cargo,
                    convoy,
                    rules,
                    draught_of(l),
                ) else {
                    continue;
                };
                let dispatch = match l.mode {
                    Mode::Rail => rules.assumptions.rail_dispatch_h,
                    _ => rules.assumptions.water_dispatch_h,
                };
                let c = rl.hours + rl.risk_h + how.hours + dispatch;
                let id = l.offset + n;
                if c < dist[id] {
                    dist[id] = c;
                    prev[id] = Some(Step::Start { terminal: t });
                    heap.push(St { cost: c, id });
                }
            }
        }
        while let Some(St { cost, id }) = heap.pop() {
            if cost > dist[id] || id == done {
                if id == done {
                    break;
                }
                continue;
            }
            let li = layer_of(&layers, id);
            let l = &layers[li];
            let n = id - l.offset;
            // перевантаження не одразу після під'їзду: спершу хоч одна ділянка
            let just_started = matches!(prev[id], Some(Step::Start { .. }));
            let mut relax = |nid: usize, c: f64, step: Step, heap: &mut BinaryHeap<St>| {
                if c < dist[nid] {
                    dist[nid] = c;
                    prev[nid] = Some(step);
                    heap.push(St { cost: c, id: nid });
                }
            };
            // ребра шару
            let outs: &[usize] = match l.mode {
                Mode::Rail => &in_.rail.expect("шар залізниці").out[n],
                _ => &in_.water.expect("шар води").out[n],
            };
            for &ei in outs {
                if let Ok(ec) = &l.eval[ei] {
                    let to_n = match l.mode {
                        Mode::Rail => in_.rail.expect("шар залізниці").edges[ei].to,
                        _ => in_.water.expect("шар води").edges[ei].to,
                    };
                    relax(
                        l.offset + to_n,
                        cost + ec.hours + ec.risk_h,
                        Step::Edge {
                            layer: li,
                            edge: ei,
                            from: id,
                        },
                        &mut heap,
                    );
                }
            }
            // перевантаження на терміналах у цьому вузлі
            for (t, att) in attach.iter().enumerate() {
                if just_started {
                    break;
                }
                if att[li] != Some(n) {
                    continue;
                }
                for (lj, l2) in layers.iter().enumerate() {
                    if lj == li || !on[lj] {
                        continue;
                    }
                    let Some(n2) = att[lj] else { continue };
                    if let Some(how) = transfer_how(
                        &in_.terminals[t],
                        end_of(l),
                        end_of(l2),
                        cargo,
                        convoy,
                        rules,
                        draught_of(l).or(draught_of(l2)),
                    ) {
                        relax(
                            l2.offset + n2,
                            cost + how.hours,
                            Step::Transfer {
                                terminal: t,
                                from: id,
                            },
                            &mut heap,
                        );
                    }
                }
                if let Some(rl) = road_from.get(&t) {
                    if let Some(how) = transfer_how(
                        &in_.terminals[t],
                        end_of(l),
                        End::Road,
                        cargo,
                        convoy,
                        rules,
                        draught_of(l),
                    ) {
                        relax(
                            done,
                            cost + how.hours + rl.hours + rl.risk_h,
                            Step::End {
                                terminal: t,
                                from: id,
                            },
                            &mut heap,
                        );
                    }
                }
            }
        }
        if prev[done].is_none() {
            let why: Vec<String> = layers
                .iter()
                .filter(|l| allowed.contains(&l.mode))
                .flat_map(|l| {
                    l.excluded
                        .iter()
                        .map(move |(k, v)| format!("{}: {k} ({v})", l.name))
                })
                .collect();
            rejected.push((
                label.to_string(),
                if starts.is_empty() || ends.is_empty() {
                    format!(
                        "немає точок перевантаження в межах {:.0} км від {}",
                        o.max_terminal_km,
                        if starts.is_empty() { "початку" } else { "кінця" }
                    )
                } else if why.is_empty() {
                    "не знайдено з'єднання між точками перевантаження (перевірте прив'язку терміналів до колій і причалів)".into()
                } else {
                    format!("шлях не знайдено; виключені ділянки — {}", why.join("; "))
                },
            ));
            continue;
        }
        // відновлення шляху
        let mut steps = Vec::new();
        let mut cur = done;
        while let Some(st) = prev[cur] {
            steps.push(st);
            cur = match st {
                Step::Start { .. } => break,
                Step::Edge { from, .. } | Step::Transfer { from, .. } | Step::End { from, .. } => {
                    from
                }
            };
        }
        steps.reverse();
        let pieces = assemble(in_, &layers, &steps, &road_to, &road_from);
        let signature: Vec<String> = pieces.iter().map(|p| p.signature()).collect();
        if seen_paths.contains(&signature) {
            continue;
        }
        seen_paths.push(signature);
        options.push(build_option(in_, o, label, pieces));
    }

    for o2 in &mut options {
        o2.score = o2.total_hours
            + o2.unknowns as f64 * o.unknown_weight_h
            + o2.coordinations as f64 * o.coordination_weight_h;
    }
    options.sort_by(|a, b| a.score.total_cmp(&b.score));
    let recommended = if options.is_empty() { None } else { Some(0) };
    if options.is_empty() {
        return Err(Error::NotFound(format!(
            "жодного варіанта перевезення не знайдено: {}",
            rejected
                .iter()
                .map(|(k, v)| format!("{k} — {v}"))
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    let mut attribution: Vec<String> = Vec::new();
    let osm = in_
        .roads
        .edges
        .iter()
        .any(|e| e.attrs.source == "OpenStreetMap")
        || in_
            .rail
            .is_some_and(|r| r.edges.iter().any(|e| e.attrs.source == "OpenStreetMap"))
        || in_
            .water
            .is_some_and(|w| w.edges.iter().any(|e| e.attrs.source == "OpenStreetMap"));
    if osm {
        attribution.push(ot_maps::attribution::OSM.to_string());
    }
    if in_.hazards.explosive_zone_count() > 0 {
        warnings.push(ot_hazards::MINE_DISCLAIMER.to_string());
    }
    Ok(Comparison {
        shipment: s.id.clone(),
        from,
        to,
        options,
        recommended,
        rejected,
        rail_loads,
        water_loads,
        assumptions: rules.assumptions.note.clone(),
        rules_status: vec![
            format!("{}: {}", in_.road_rules.code, in_.road_rules.status),
            format!("{} ({}): {}", rules.code, rules.name, rules.status),
        ],
        warnings,
        attribution,
    })
}

fn end_of(l: &Layer) -> End {
    match &l.kind {
        LayerKind::Rail(r) => End::Rail(r.gauge_mm),
        LayerKind::Water(w) => End::Water(w.loading),
    }
}

fn draught_of(l: &Layer) -> Option<f64> {
    match &l.kind {
        LayerKind::Water(w) => Some(w.draught_m),
        _ => None,
    }
}

fn layer_of(layers: &[Layer], id: usize) -> usize {
    layers
        .iter()
        .rposition(|l| l.offset <= id)
        .expect("стан належить шару")
}

fn excluded_of(eval: &[std::result::Result<EdgeCost, String>]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for e in eval {
        if let Err(r) = e {
            *m.entry(r.clone()).or_default() += 1;
        }
    }
    m
}

// ---------- складання варіанта ----------

enum Piece {
    Road {
        leg: Box<RoadLeg>,
        from: String,
        to: String,
    },
    Main {
        mode: Mode,
        vehicle: String,
        from: String,
        to: String,
        edges: Vec<(usize, EdgeCost)>,
        load_note: Vec<String>,
        rail: Option<RailLoad>,
    },
    Transfer(Transfer),
}

impl Piece {
    fn signature(&self) -> String {
        match self {
            Piece::Road { from, to, .. } => format!("road:{from}->{to}"),
            Piece::Main { vehicle, edges, .. } => format!(
                "{vehicle}:{}",
                edges
                    .iter()
                    .map(|e| e.0.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Piece::Transfer(t) => format!("t:{}:{}:{}", t.terminal, t.from, t.to),
        }
    }
}

fn copy_leg(rl: &RoadLeg) -> RoadLeg {
    RoadLeg {
        plan: rl.plan.clone(),
        hours: rl.hours,
        risk_h: rl.risk_h,
    }
}

fn assemble(
    in_: &MultimodalInput,
    layers: &[Layer],
    steps: &[Step],
    road_to: &HashMap<usize, RoadLeg>,
    road_from: &HashMap<usize, RoadLeg>,
) -> Vec<Piece> {
    let s = in_.shipment;
    let tname = |t: usize| in_.terminals[t].name.clone();
    let transfer = |t: usize, a: End, b: End, d: Option<f64>| -> Option<Piece> {
        let how = transfer_how(
            &in_.terminals[t],
            a,
            b,
            &s.cargo,
            &s.convoy,
            in_.mode_rules,
            d,
        )?;
        Some(Piece::Transfer(Transfer {
            terminal: tname(t),
            from: a.label(),
            to: b.label(),
            method: how.method,
            hours: how.hours,
            notes: how.notes,
        }))
    };
    let mut out = Vec::new();
    let mut at_terminal: Option<usize> = None;
    let mut prev_end = End::Road;
    let mut prev_draught: Option<f64> = None;
    let mut leg_from = String::new();
    let mut cur: Option<usize> = None;
    let mut edges: Vec<(usize, EdgeCost)> = Vec::new();
    let flush = |out: &mut Vec<Piece>,
                 li: usize,
                 edges: &mut Vec<(usize, EdgeCost)>,
                 from: &str,
                 to: String| {
        let l = &layers[li];
        let (rail, load_note) = match &l.kind {
            LayerKind::Rail(r) => (Some(r.clone()), r.notes.clone()),
            LayerKind::Water(w) => (None, w.notes.clone()),
        };
        out.push(Piece::Main {
            mode: l.mode,
            vehicle: l.name.clone(),
            from: from.to_string(),
            to,
            edges: std::mem::take(edges),
            load_note,
            rail,
        });
    };
    for st in steps {
        match *st {
            Step::Start { terminal } => {
                out.push(Piece::Road {
                    leg: Box::new(copy_leg(&road_to[&terminal])),
                    from: "початок".into(),
                    to: tname(terminal),
                });
                at_terminal = Some(terminal);
                prev_end = End::Road;
                leg_from = tname(terminal);
            }
            Step::Edge { layer, edge, .. } => {
                if cur != Some(layer) {
                    if let Some(t) = at_terminal {
                        let l = &layers[layer];
                        if let Some(p) =
                            transfer(t, prev_end, end_of(l), prev_draught.or(draught_of(l)))
                        {
                            out.push(p);
                        }
                    }
                    cur = Some(layer);
                }
                if let Ok(ec) = &layers[layer].eval[edge] {
                    edges.push((edge, ec.clone()));
                }
            }
            Step::Transfer { terminal, from } => {
                let li = layer_of(layers, from);
                flush(&mut out, li, &mut edges, &leg_from, tname(terminal));
                at_terminal = Some(terminal);
                prev_end = end_of(&layers[li]);
                prev_draught = draught_of(&layers[li]);
                leg_from = tname(terminal);
                cur = None;
            }
            Step::End { terminal, from } => {
                let li = layer_of(layers, from);
                flush(&mut out, li, &mut edges, &leg_from, tname(terminal));
                if let Some(p) = transfer(
                    terminal,
                    end_of(&layers[li]),
                    End::Road,
                    draught_of(&layers[li]),
                ) {
                    out.push(p);
                }
                out.push(Piece::Road {
                    leg: Box::new(copy_leg(&road_from[&terminal])),
                    from: tname(terminal),
                    to: "місце призначення".into(),
                });
            }
        }
    }
    out
}

fn build_option(
    in_: &MultimodalInput,
    o: &MultimodalOptions,
    label: &str,
    pieces: Vec<Piece>,
) -> TransportOption {
    let rules = in_.mode_rules;
    let s = in_.shipment;
    let need_road =
        s.convoy.height_m + RoutingOptions::from_limits(&in_.road_rules.limits).height_margin_m;
    let mut legs = Vec::new();
    let mut transfers = Vec::new();
    let mut overhead: Vec<OverheadCheck> = Vec::new();
    let mut flags: BTreeSet<&'static str> = BTreeSet::new();
    let mut risks: Vec<String> = Vec::new();
    let mut km: BTreeMap<String, f64> = BTreeMap::new();
    let mut moving = 0.0;
    let mut handling = 0.0;
    let mut road_facts = RouteFacts::default();
    let mut road_used = false;
    let mut modes: Vec<Mode> = Vec::new();
    let mut order: Vec<Part> = Vec::new();
    for p in pieces {
        match p {
            Piece::Road { leg, from, to } => {
                let Some(plan) = leg.plan else { continue };
                road_used = true;
                if !modes.contains(&Mode::Road) {
                    modes.push(Mode::Road);
                }
                let f = plan.route_facts();
                for r in f.regions {
                    if !road_facts.regions.contains(&r) {
                        road_facts.regions.push(r);
                    }
                }
                road_facts.rail_crossings += f.rail_crossings;
                road_facts.bridges += f.bridges;
                road_facts.power_lines += f.power_lines;
                road_facts.near_mine_zone |= f.near_mine_zone;
                road_facts.urban |= f.urban;
                overhead.extend(road_checks(
                    &plan,
                    in_.roads,
                    need_road,
                    &o.allow,
                    &rules.overhead,
                ));
                for w in &plan.warnings {
                    if !risks.contains(w) {
                        risks.push(w.clone());
                    }
                }
                moving += plan.est_hours;
                *km.entry(Mode::Road.label_uk().into()).or_default() += plan.length_m / 1000.0;
                let mut ways: Vec<String> = Vec::new();
                for l in &plan.legs {
                    if ways.last() != Some(&l.road) {
                        ways.push(l.road.clone());
                    }
                }
                order.push(Part::Leg(legs.len()));
                legs.push(Leg {
                    mode: Mode::Road,
                    vehicle: format!(
                        "{}{}",
                        s.convoy.tractor,
                        s.convoy
                            .trailer
                            .as_ref()
                            .map(|t| format!(" + {t}"))
                            .unwrap_or_default()
                    ),
                    from,
                    to,
                    length_km: plan.length_m / 1000.0,
                    hours: plan.est_hours,
                    ways,
                    polyline: plan.polyline.clone(),
                    notes: Vec::new(),
                });
            }
            Piece::Main {
                mode,
                vehicle,
                from,
                to,
                edges,
                load_note,
                rail,
            } => {
                if !modes.contains(&mode) {
                    modes.push(mode);
                }
                match &rail {
                    Some(r) => {
                        flags.insert("rail_used");
                        if r.within_gauge != Some(true) {
                            flags.insert("rail_out_of_gauge");
                        }
                        if r.lateral_out {
                            flags.insert("rail_lateral_out_of_gauge");
                        }
                        if r.upper_out {
                            flags.insert("rail_upper_out_of_gauge");
                        }
                    }
                    None => {
                        flags.insert("water_used");
                    }
                }
                let mut poly: Vec<LatLon> = Vec::new();
                let mut ways: Vec<String> = Vec::new();
                let mut hours = 0.0;
                let mut len = 0.0;
                let mut notes = load_note;
                for (ei, ec) in edges {
                    let (geom, name, length) = match mode {
                        Mode::Rail => {
                            let e = &in_.rail.expect("залізниця").edges[ei];
                            (&e.geometry, &e.attrs.name, e.length_m)
                        }
                        _ => {
                            let e = &in_.water.expect("вода").edges[ei];
                            (&e.geometry, &e.attrs.name, e.length_m)
                        }
                    };
                    hours += ec.hours;
                    len += length;
                    for f in ec.flags {
                        flags.insert(f);
                    }
                    for n in ec.notes {
                        if !notes.contains(&n) {
                            notes.push(n);
                        }
                    }
                    for c in ec.overhead {
                        if !overhead
                            .iter()
                            .any(|x| x.kind == c.kind && x.at.haversine_m(&c.at) < 30.0)
                        {
                            overhead.push(c);
                        }
                    }
                    if poly.is_empty() {
                        poly.extend_from_slice(geom);
                    } else {
                        poly.extend_from_slice(&geom[1..]);
                    }
                    if ways.last() != Some(name) {
                        ways.push(name.clone());
                    }
                }
                moving += hours;
                *km.entry(mode.label_uk().into()).or_default() += len / 1000.0;
                let dispatch = match mode {
                    Mode::Rail => rules.assumptions.rail_dispatch_h,
                    _ => rules.assumptions.water_dispatch_h,
                };
                handling += dispatch;
                notes.push(format!(
                    "очікування подачі {} — {dispatch:.0} год (припущення)",
                    if mode == Mode::Rail {
                        "вагона"
                    } else {
                        "судна"
                    }
                ));
                order.push(Part::Leg(legs.len()));
                legs.push(Leg {
                    mode,
                    vehicle,
                    from,
                    to,
                    length_km: len / 1000.0,
                    hours,
                    polyline: poly,
                    ways,
                    notes,
                });
            }
            Piece::Transfer(t) => {
                flags.insert("transfer_used");
                if (t.from.contains("1520") && t.to.contains("1435"))
                    || (t.from.contains("1435") && t.to.contains("1520"))
                {
                    flags.insert("rail_gauge_change");
                }
                handling += t.hours;
                order.push(Part::Transfer(transfers.len()));
                transfers.push(t);
            }
        }
    }
    for c in &overhead {
        match c.status {
            OverheadStatus::Measure => {
                flags.insert("overhead_unknown");
            }
            OverheadStatus::Lift => {
                flags.insert("overhead_lift");
            }
            _ => {}
        }
        match c.kind {
            OverheadKind::AntiDroneNet => {
                flags.insert("antidrone_net");
            }
            OverheadKind::TreeCanopy => {
                flags.insert("tree_canopy");
            }
            _ => {}
        }
    }
    let unknowns = overhead
        .iter()
        .filter(|c| c.status == OverheadStatus::Measure)
        .count();
    let coordinations = overhead
        .iter()
        .filter(|c| c.status == OverheadStatus::Lift)
        .count();
    // план дозволів: дорожні правила для дорожніх ділянок + правила режимів
    let road_assess = road_used.then(|| {
        ot_rules::assess(
            in_.road_rules,
            &s.convoy,
            Facts::from_convoy(&s.convoy).with_route(&road_facts),
        )
    });
    let mut f = Facts::from_convoy(&s.convoy);
    f.set("cargo_mass_t", s.cargo.mass_t);
    for fl in &flags {
        f.set_flag(fl, true);
    }
    let mj = rules.as_jurisdiction(&in_.road_rules.limits, in_.road_rules.language);
    let mode_assess = Assessment {
        jurisdiction: mj.code.clone(),
        oversize: false,
        overweight: false,
        exceedances: Vec::new(),
        requirements: mj
            .requirements
            .iter()
            .filter(|r| r.when.eval(&f))
            .map(|r| TriggeredRequirement {
                rule: r.clone(),
                because: r.when.describe(),
            })
            .collect(),
        data_issues: Vec::new(),
        facts: f,
    };
    let mut parts: Vec<(&Jurisdiction, &Assessment)> = Vec::new();
    if let Some(a) = &road_assess {
        parts.push((in_.road_rules, a));
    }
    parts.push((&mj, &mode_assess));
    let permits = ot_publicist::plan(&parts);
    overhead.sort_by_key(|c| std::cmp::Reverse(c.status));
    TransportOption {
        label: label.to_string(),
        modes,
        legs,
        transfers,
        order,
        total_hours: moving + handling,
        moving_hours: moving,
        handling_hours: handling,
        km_by_mode: km,
        overhead,
        risks,
        unknowns,
        coordinations,
        flags: flags.into_iter().map(String::from).collect(),
        permits,
        score: 0.0,
    }
}
