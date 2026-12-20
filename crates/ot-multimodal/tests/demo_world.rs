//! Наскрізна перевірка на демо-світі з data/multimodal (вигадані дані).

use ot_core::{LatLon, Shipment};
use ot_hazards::HazardIndex;
use ot_maps::{terminals::load_terminals, Mode, RailNetwork, RoadNetwork, WaterNetwork};
use ot_multimodal::{
    compare, ModeRules, MultimodalInput, MultimodalOptions, OverheadAllowances, OverheadStatus,
    Vehicles,
};
use ot_rules::Jurisdiction;
use std::path::PathBuf;

fn data() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

struct World {
    s: Shipment,
    roads: RoadNetwork,
    rail: RailNetwork,
    water: WaterNetwork,
    terminals: Vec<ot_maps::Terminal>,
    vehicles: Vehicles,
    hz: HazardIndex,
    ua: Jurisdiction,
    modes: ModeRules,
}

fn world() -> World {
    let d = data();
    let m = d.join("multimodal");
    let mut roads = RoadNetwork::load_geojson(&m.join("roads.geojson")).unwrap();
    let (marks, _) = ot_maps::geojson::load(&m.join("overhead_marks.geojson")).unwrap();
    assert!(roads.apply_overhead_marks(&marks, 20.0) > 0);
    World {
        s: Shipment::load(&d.join("shipments/bulldozer_lowbed.json")).unwrap(),
        roads,
        rail: RailNetwork::load_geojson(&m.join("rail.geojson")).unwrap(),
        water: WaterNetwork::load_geojson(&m.join("water.geojson")).unwrap(),
        terminals: load_terminals(&m.join("terminals.geojson")).unwrap(),
        vehicles: Vehicles::load(&m.join("vehicles.json")).unwrap(),
        hz: HazardIndex::empty(LatLon::new(50.4, 30.5)),
        ua: Jurisdiction::builtin("UA").unwrap(),
        modes: ModeRules::builtin("UA").unwrap(),
    }
}

fn input(w: &World) -> MultimodalInput<'_> {
    MultimodalInput {
        shipment: &w.s,
        roads: &w.roads,
        rail: Some(&w.rail),
        water: Some(&w.water),
        terminals: &w.terminals,
        vehicles: &w.vehicles,
        hazards: &w.hz,
        dem: None,
        road_rules: &w.ua,
        mode_rules: &w.modes,
    }
}

const FROM: LatLon = LatLon::new(50.400, 30.500);
const TO: LatLon = LatLon::new(49.745, 31.470);

#[test]
fn road_blocked_rail_and_water_compared() {
    let w = world();
    let c = compare(&input(&w), FROM, TO, &MultimodalOptions::default()).unwrap();
    let md = c.to_markdown();
    // дорогою не проїхати: сітка, гілки (як низькі споруди) і ЛЕП 4,0 м
    let road = c.rejected.iter().find(|r| r.0 == "Лише дорога").expect(&md);
    assert!(
        road.1.contains("низька споруда") && road.1.contains("ЛЕП"),
        "{}",
        road.1
    );
    let rail = c
        .options
        .iter()
        .find(|o| o.modes.contains(&Mode::Rail))
        .expect(&md);
    let water = c
        .options
        .iter()
        .find(|o| o.modes.contains(&Mode::Water))
        .expect(&md);
    assert_eq!(c.recommended, Some(0));
    assert!(rail.total_hours < water.total_hours, "{md}");
    assert_eq!(c.options[0].label, rail.label);
    // залізниця: транспортер з низькою площадкою, негабарит, погодження з УЗ і контактна мережа
    assert!(
        rail.legs.iter().any(|l| l.vehicle.contains("Транспортер")),
        "{md}"
    );
    for f in [
        "rail_out_of_gauge",
        "rail_upper_out_of_gauge",
        "rail_electrified",
        "rail_unknown_structures",
    ] {
        assert!(rail.flags.iter().any(|x| x == f), "{f}: {:?}", rail.flags);
    }
    let ids: Vec<&str> = rail.permits.items.iter().map(|i| i.id.as_str()).collect();
    assert!(
        ids.contains(&"ua_rail_out_of_gauge") && ids.contains(&"ua_rail_catenary"),
        "{ids:?}"
    );
    assert!(
        ids.contains(&"ua_route_approval"),
        "дорожні під'їзди теж потребують погодження: {ids:?}"
    );
    // перевантаження: своїм ходом через рампу на обох станціях
    assert_eq!(rail.transfers.len(), 2, "{md}");
    assert!(
        rail.transfers.iter().all(|t| t.method.contains("рамп")),
        "{md}"
    );
    // вода: баржа з рампою ро-ро, шлюз, ЛЕП над Дніпром з відомою висотою
    assert!(
        water.legs.iter().any(|l| l.vehicle.contains("Баржа")),
        "{md}"
    );
    assert!(water.flags.iter().any(|x| x == "water_lock"));
    assert!(water
        .permits
        .items
        .iter()
        .any(|i| i.id == "ua_water_status"));
    assert!(water.overhead.iter().any(|o| o.mode == Mode::Water
        && o.voltage_kv == Some(330.0)
        && o.status == OverheadStatus::Clear));
    // закрита ділянка Дніпра не використана
    assert!(water
        .legs
        .iter()
        .all(|l| l.ways.iter().all(|w| !w.contains("нижче"))));
    // заміряна сітка на під'їзді (4,6 м) — висоти достатньо
    assert!(
        rail.overhead
            .iter()
            .any(|o| o.kind == ot_maps::OverheadKind::AntiDroneNet
                && o.status == OverheadStatus::Clear),
        "{md}"
    );
    // ЛЕП над колією 9 м — достатньо; шляхопровід над колією без висоти — уточнити
    assert!(rail
        .overhead
        .iter()
        .any(|o| o.mode == Mode::Rail && o.status == OverheadStatus::Clear));
    assert!(rail
        .overhead
        .iter()
        .any(|o| o.mode == Mode::Rail && o.status == OverheadStatus::Measure));
    assert!(md.contains("Перешкоди над шляхом") && md.contains("План дозволів"));
    let gj = c.to_geojson();
    assert!(gj["features"].as_array().unwrap().len() > 5);
}

#[test]
fn power_line_lift_brings_road_option_with_separate_step() {
    let w = world();
    let o = MultimodalOptions {
        allow: OverheadAllowances {
            power_line_lift: true,
        },
        ..Default::default()
    };
    let c = compare(&input(&w), FROM, TO, &o).unwrap();
    let md = c.to_markdown();
    let road = c
        .options
        .iter()
        .find(|o| o.label == "Лише дорога")
        .expect(&md);
    assert!(
        road.overhead
            .iter()
            .any(|x| x.status == OverheadStatus::Lift),
        "{md}"
    );
    assert!(road
        .permits
        .items
        .iter()
        .any(|i| i.id == "ua_overhead_lift"));
    // дорожній варіант найшвидший, але з окремим погодженням підняття дротів
    assert_eq!(c.options[0].label, "Лише дорога", "{md}");
    assert!(road.coordinations >= 1);
    // під заміряною сіткою на під'їзді (4,6 м) висоти достатньо, порада — не знімати
    assert!(road.permits.items.iter().any(|i| i.id == "ua_overhead_net"));
}

#[test]
fn tall_cargo_cannot_go_under_contact_wire() {
    let mut w = world();
    // 4,9 м вантажу: на транспортері верх 5,8 м — не нижче найменшої проєктної висоти проводу 5,75 м
    w.s.cargo.height_m = 4.9;
    w.s.convoy.height_m = 5.8;
    let c = compare(&input(&w), FROM, TO, &MultimodalOptions::default());
    let c = c.unwrap();
    assert!(
        c.options.iter().all(|o| !o.modes.contains(&Mode::Rail)),
        "{}",
        c.to_markdown()
    );
    let why = c
        .rejected
        .iter()
        .find(|r| r.0 == "Через залізницю")
        .unwrap();
    assert!(why.1.contains("контактного проводу"), "{}", why.1);
}

#[test]
fn power_line_lift_is_separate_step_on_rail() {
    let mut w = world();
    // ЛЕП над колією стала нижчою за вантаж
    for e in &mut w.rail.edges {
        for o in &mut e.attrs.overhead {
            if o.kind == ot_maps::OverheadKind::PowerLine {
                o.height_m = Some(4.0);
            }
        }
    }
    let no = compare(&input(&w), FROM, TO, &MultimodalOptions::default()).unwrap();
    assert!(no.options.iter().all(|o| !o.modes.contains(&Mode::Rail)));
    let o = MultimodalOptions {
        allow: OverheadAllowances {
            power_line_lift: true,
        },
        ..Default::default()
    };
    let yes = compare(&input(&w), FROM, TO, &o).unwrap();
    let rail = yes
        .options
        .iter()
        .find(|o| o.modes.contains(&Mode::Rail))
        .unwrap();
    assert!(rail
        .overhead
        .iter()
        .any(|x| x.status == OverheadStatus::Lift));
    assert!(rail
        .permits
        .items
        .iter()
        .any(|i| i.id == "ua_overhead_lift"));
}
