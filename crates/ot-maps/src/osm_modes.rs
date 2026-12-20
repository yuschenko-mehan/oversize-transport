//! Імпорт залізниць, водних шляхів і точок перевантаження з OpenStreetMap.
//!
//! Окремий прохід файлу (той самий `.osm.pbf` чи `.osm`, що й для доріг). Для кожної колії й
//! водного шляху зберігає обмеження й перетини з ЛЕП, кабелями та мостами над ними — висоти
//! в OSM майже завжди немає, тож такі місця позначаються для уточнення й заміру. Станції, порти
//! й крани з OSM — лише **кандидати** на перевантаження (`verified=false`): вантажопідйомність
//! кранів і рампи треба підтвердити у власника.

use crate::attribution;
use crate::bbox::BBox;
use crate::osm::{read_file, Element};
use crate::overhead::{osm_voltage_kv, OverheadItem, OverheadKind};
use crate::terminals::{Equipment, EquipmentKind, Mode, Terminal};
use ot_core::geo::segments_intersect;
use ot_core::{LatLon, LocalFrame, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct ModesImportOptions {
    pub bbox: BBox,
    pub rail: bool,
    pub water: bool,
    /// Брати всі річки, а не лише позначені як судноплавні (`CEMT`, `ship=yes`, `maxdraught`, фарватер).
    pub all_rivers: bool,
    pub terminals: bool,
}

impl ModesImportOptions {
    pub fn new(bbox: BBox) -> Self {
        Self {
            bbox,
            rail: true,
            water: true,
            all_rivers: false,
            terminals: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ModesStats {
    pub rail_ways: usize,
    pub rail_km: f64,
    pub electrified_ways: usize,
    pub water_ways: usize,
    pub water_km: f64,
    pub locks: usize,
    pub power_line_crossings_rail: usize,
    pub power_line_crossings_water: usize,
    pub bridges_over_rail: usize,
    pub bridges_over_water: usize,
    pub terminal_candidates: usize,
    pub cranes: usize,
}

#[derive(Debug, Default)]
pub struct ModesImport {
    pub rail: Vec<Value>,
    pub water: Vec<Value>,
    pub terminals: Vec<Terminal>,
    pub stats: ModesStats,
}

fn tag<'a>(tags: &'a [(String, String)], k: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(kk, _)| kk == k)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some(v) if !matches!(v, "no" | "false" | "0"))
}

#[derive(Clone)]
struct Way {
    id: i64,
    refs: Vec<i64>,
    tags: Vec<(String, String)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Over {
    Wire(OverheadKind),
    Bridge,
}

type Tags = Vec<(String, String)>;

#[derive(Default)]
struct Col {
    nodes: HashMap<i64, LatLon>,
    lock_nodes: Vec<i64>,
    rail: Vec<Way>,
    water: Vec<Way>,
    over: Vec<(Way, Over)>,
    places: Vec<(LatLon, Tags, i64)>,
    area_places: Vec<Way>,
    cranes: Vec<(LatLon, Tags)>,
}

fn is_rail(tags: &[(String, String)]) -> bool {
    matches!(tag(tags, "railway"), Some("rail" | "narrow_gauge"))
}

fn is_water(tags: &[(String, String)], o: &ModesImportOptions) -> bool {
    let ww = tag(tags, "waterway");
    match ww {
        Some("fairway") => true,
        Some("river" | "canal" | "lock") => {
            o.all_rivers
                || tag(tags, "CEMT").is_some()
                || yes(tag(tags, "ship"))
                || tag(tags, "maxdraught").is_some()
                || ww == Some("lock")
        }
        _ => false,
    }
}

fn place_kind(tags: &[(String, String)]) -> Option<Mode> {
    if matches!(tag(tags, "railway"), Some("station" | "yard"))
        && tag(tags, "station") != Some("subway")
    {
        return Some(Mode::Rail);
    }
    if tag(tags, "landuse") == Some("port")
        || tag(tags, "industrial") == Some("port")
        || yes(tag(tags, "harbour"))
        || matches!(tag(tags, "seamark:type"), Some("harbour" | "harbour_basin"))
    {
        return Some(Mode::Water);
    }
    None
}

/// Імпорт з файлу.
pub fn import_modes_file(path: &Path, o: &ModesImportOptions) -> Result<ModesImport> {
    let mut c = Col::default();
    read_file(path, &mut |el| match el {
        Element::Node { id, lat, lon, tags } => {
            let p = LatLon::new(lat, lon);
            if !o.bbox.contains(&p) {
                return;
            }
            c.nodes.insert(id, p);
            if tags.is_empty() {
                return;
            }
            if tag(tags, "waterway") == Some("lock_gate") {
                c.lock_nodes.push(id);
            }
            if o.terminals {
                if tag(tags, "man_made") == Some("crane") {
                    c.cranes.push((p, tags.to_vec()));
                } else if place_kind(tags).is_some() {
                    c.places.push((p, tags.to_vec(), id));
                }
            }
        }
        Element::Way { id, refs, tags } => {
            if refs.len() < 2 {
                return;
            }
            let w = || Way {
                id,
                refs: refs.to_vec(),
                tags: tags.to_vec(),
            };
            if o.rail && is_rail(tags) {
                c.rail.push(w());
            }
            if o.water && is_water(tags, o) {
                c.water.push(w());
            }
            if matches!(tag(tags, "power"), Some("line" | "minor_line")) {
                c.over.push((w(), Over::Wire(OverheadKind::PowerLine)));
            } else if tag(tags, "seamark:type") == Some("cable_overhead") {
                c.over.push((w(), Over::Wire(OverheadKind::Cable)));
            }
            if yes(tag(tags, "bridge"))
                && (tag(tags, "highway").is_some() || tag(tags, "railway").is_some())
            {
                c.over.push((w(), Over::Bridge));
            }
            if o.terminals && place_kind(tags).is_some() {
                c.area_places.push(w());
            }
            if o.terminals && tag(tags, "man_made") == Some("crane") {
                if let Some(p) = refs.iter().find_map(|r| c.nodes.get(r)) {
                    c.cranes.push((*p, tags.to_vec()));
                }
            }
        }
        Element::Relation { .. } => {}
    })?;
    Ok(finish(c, o))
}

/// Частини лінії з відомими координатами (точки поза ділянкою розривають лінію).
fn pieces(c: &Col, refs: &[i64]) -> Vec<Vec<(i64, LatLon)>> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for r in refs {
        match c.nodes.get(r) {
            Some(p) => cur.push((*r, *p)),
            None => {
                if cur.len() >= 2 {
                    out.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            }
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    out
}

const CELL: f64 = 0.01;

fn cell(p: &LatLon) -> (i32, i32) {
    ((p.lat / CELL).floor() as i32, (p.lon / CELL).floor() as i32)
}

struct OverSeg {
    a: (i64, LatLon),
    b: (i64, LatLon),
    idx: usize,
}

fn finish(c: Col, o: &ModesImportOptions) -> ModesImport {
    // сітковий індекс відрізків перешкод над шляхом
    let mut segs: Vec<OverSeg> = Vec::new();
    for (i, (w, _)) in c.over.iter().enumerate() {
        for piece in pieces(&c, &w.refs) {
            for s in piece.windows(2) {
                segs.push(OverSeg {
                    a: s[0],
                    b: s[1],
                    idx: i,
                });
            }
        }
    }
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (si, s) in segs.iter().enumerate() {
        let (c0, c1) = (cell(&s.a.1), cell(&s.b.1));
        for la in c0.0.min(c1.0)..=c0.0.max(c1.0) {
            for lo in c0.1.min(c1.1)..=c0.1.max(c1.1) {
                grid.entry((la, lo)).or_default().push(si);
            }
        }
    }
    let crossings = |w: &Way, piece: &[(i64, LatLon)]| -> Vec<OverheadItem> {
        let mut found: Vec<(usize, OverheadItem)> = Vec::new();
        let frame = LocalFrame::new(piece[0].1);
        for s in piece.windows(2) {
            let (c0, c1) = (cell(&s[0].1), cell(&s[1].1));
            for la in c0.0.min(c1.0)..=c0.0.max(c1.0) {
                for lo in c0.1.min(c1.1)..=c0.1.max(c1.1) {
                    for &si in grid.get(&(la, lo)).into_iter().flatten() {
                        let os = &segs[si];
                        let (ow, kind) = &c.over[os.idx];
                        if ow.id == w.id || found.iter().any(|(i, _)| *i == os.idx) {
                            continue;
                        }
                        // міст зі спільною точкою — це перехрестя на одному рівні, а не проїзд під ним
                        if *kind == Over::Bridge
                            && (ow.refs.contains(&s[0].0) || ow.refs.contains(&s[1].0))
                        {
                            continue;
                        }
                        let xy = |p: &LatLon| frame.to_xy(p);
                        if !segments_intersect(xy(&s[0].1), xy(&s[1].1), xy(&os.a.1), xy(&os.b.1)) {
                            continue;
                        }
                        let t = &ow.tags;
                        let at = LatLon::new(
                            (os.a.1.lat + os.b.1.lat + s[0].1.lat + s[1].1.lat) / 4.0,
                            (os.a.1.lon + os.b.1.lon + s[0].1.lon + s[1].1.lon) / 4.0,
                        );
                        let item = match kind {
                            Over::Wire(k) => OverheadItem {
                                kind: *k,
                                at,
                                height_m: tag(t, "seamark:cable_overhead:vertical_clearance")
                                    .and_then(crate::geojson::parse_measure),
                                voltage_kv: tag(t, "voltage").and_then(osm_voltage_kv),
                                name: tag(t, "name").map(String::from),
                                source: Some("OpenStreetMap".into()),
                            },
                            Over::Bridge => OverheadItem {
                                kind: OverheadKind::Bridge,
                                at,
                                height_m: tag(t, "seamark:bridge:clearance_height")
                                    .and_then(crate::geojson::parse_measure),
                                voltage_kv: None,
                                name: tag(t, "name").or(tag(t, "ref")).map(String::from),
                                source: Some("OpenStreetMap".into()),
                            },
                        };
                        found.push((os.idx, item));
                    }
                }
            }
        }
        found.into_iter().map(|(_, i)| i).collect()
    };
    let mut stats = ModesStats::default();
    let mut rail = Vec::new();
    for w in &c.rail {
        for piece in pieces(&c, &w.refs) {
            let over = crossings(w, &piece);
            stats.rail_ways += 1;
            stats.rail_km += polyline_km(&piece);
            stats.power_line_crossings_rail += over
                .iter()
                .filter(|i| i.kind == OverheadKind::PowerLine)
                .count();
            stats.bridges_over_rail += over
                .iter()
                .filter(|i| i.kind == OverheadKind::Bridge)
                .count();
            let t = &w.tags;
            let electrified = matches!(tag(t, "electrified"), Some("contact_line" | "yes"));
            stats.electrified_ways += electrified as usize;
            let mut p = Map::new();
            p.insert("railway".into(), json!(tag(t, "railway").unwrap_or("rail")));
            for k in [
                "name",
                "name:uk",
                "ref",
                "gauge",
                "electrified",
                "voltage",
                "frequency",
                "usage",
                "service",
                "maxaxleload",
                "operator",
            ] {
                if let Some(v) = tag(t, k) {
                    p.insert(k.into(), json!(v));
                }
            }
            for k in ["bridge", "tunnel"] {
                if yes(tag(t, k)) {
                    p.insert(k.into(), json!(true));
                }
            }
            p.insert("osm_way".into(), json!(w.id));
            p.insert("source".into(), json!("OpenStreetMap"));
            if !over.is_empty() {
                p.insert(
                    "overhead".into(),
                    Value::Array(over.iter().map(|i| i.to_json()).collect()),
                );
            }
            rail.push(feature(&piece, p));
        }
    }
    let mut water = Vec::new();
    for w in &c.water {
        for piece in pieces(&c, &w.refs) {
            let over = crossings(w, &piece);
            stats.water_ways += 1;
            stats.water_km += polyline_km(&piece);
            stats.power_line_crossings_water += over.iter().filter(|i| i.kind.is_wire()).count();
            stats.bridges_over_water += over
                .iter()
                .filter(|i| i.kind == OverheadKind::Bridge)
                .count();
            let t = &w.tags;
            let lock = tag(t, "waterway") == Some("lock")
                || yes(tag(t, "lock"))
                || piece.iter().any(|(id, _)| c.lock_nodes.contains(id));
            stats.locks += lock as usize;
            let mut p = Map::new();
            p.insert(
                "waterway".into(),
                json!(tag(t, "waterway").unwrap_or("river")),
            );
            for k in [
                "name",
                "name:uk",
                "CEMT",
                "maxdraught",
                "maxwidth",
                "maxlength",
                "maxheight",
                "lock:name",
            ] {
                if let Some(v) = tag(t, k) {
                    p.insert(k.into(), json!(v));
                }
            }
            if lock {
                p.insert("lock".into(), json!(true));
            }
            p.insert("osm_way".into(), json!(w.id));
            p.insert("source".into(), json!("OpenStreetMap"));
            if !over.is_empty() {
                p.insert(
                    "overhead".into(),
                    Value::Array(over.iter().map(|i| i.to_json()).collect()),
                );
            }
            water.push(feature(&piece, p));
        }
    }
    // кандидати на перевантаження
    let mut terminals: Vec<Terminal> = Vec::new();
    let mut add_place = |at: LatLon, t: &[(String, String)], id: String| {
        let Some(mode) = place_kind(t) else { return };
        let mut modes = vec![Mode::Road, mode];
        if mode == Mode::Water && tag(t, "railway").is_some() {
            modes.push(Mode::Rail);
        }
        terminals.push(Terminal {
            id,
            name: tag(t, "name:uk")
                .or(tag(t, "name"))
                .unwrap_or(match mode {
                    Mode::Rail => "станція (OSM)",
                    _ => "порт / причал (OSM)",
                })
                .to_string(),
            at,
            modes,
            gauges_mm: tag(t, "gauge")
                .and_then(|g| g.parse().ok())
                .into_iter()
                .collect(),
            equipment: Vec::new(),
            quay_max_draught_m: None,
            verified: false,
            operator: tag(t, "operator").map(String::from),
            source: "OpenStreetMap".into(),
            note: "кандидат з OpenStreetMap: наявність рамп і кранів, вантажопідйомність і доступ підтвердити у власника".into(),
        });
    };
    for (p, t, id) in &c.places {
        add_place(*p, t, format!("osm-n{id}"));
    }
    for w in &c.area_places {
        let pts: Vec<LatLon> = w
            .refs
            .iter()
            .filter_map(|r| c.nodes.get(r))
            .copied()
            .collect();
        if pts.is_empty() {
            continue;
        }
        let n = pts.len() as f64;
        let at = LatLon::new(
            pts.iter().map(|p| p.lat).sum::<f64>() / n,
            pts.iter().map(|p| p.lon).sum::<f64>() / n,
        );
        add_place(at, &w.tags, format!("osm-w{}", w.id));
    }
    for (p, t) in &c.cranes {
        stats.cranes += 1;
        if let Some(term) = terminals
            .iter_mut()
            .filter(|tm| tm.at.haversine_m(p) < 1_000.0)
            .min_by(|a, b| a.at.haversine_m(p).total_cmp(&b.at.haversine_m(p)))
        {
            term.equipment.push(Equipment {
                kind: if tag(t, "crane:type") == Some("gantry_crane") {
                    EquipmentKind::GantryCrane
                } else {
                    EquipmentKind::Crane
                },
                capacity_t: None,
                note: "кран з OpenStreetMap: вантажопідйомність невідома".into(),
            });
        }
    }
    stats.terminal_candidates = terminals.len();
    let _ = o;
    ModesImport {
        rail,
        water,
        terminals,
        stats,
    }
}

fn polyline_km(piece: &[(i64, LatLon)]) -> f64 {
    piece
        .windows(2)
        .map(|w| w[0].1.haversine_m(&w[1].1))
        .sum::<f64>()
        / 1000.0
}

fn feature(piece: &[(i64, LatLon)], props: Map<String, Value>) -> Value {
    json!({
        "type": "Feature",
        "geometry": {"type": "LineString",
            "coordinates": piece.iter().map(|(_, p)| vec![(p.lon * 1e7).round() / 1e7, (p.lat * 1e7).round() / 1e7]).collect::<Vec<_>>()},
        "properties": Value::Object(props),
    })
}

fn collection(features: Vec<Value>) -> Value {
    json!({"type": "FeatureCollection", "features": features})
}

impl ModesImport {
    pub fn rail_geojson(&self) -> Value {
        collection(self.rail.clone())
    }
    pub fn water_geojson(&self) -> Value {
        collection(self.water.clone())
    }
    pub fn terminals_geojson(&self) -> Value {
        collection(self.terminals.iter().map(|t| t.to_feature_json()).collect())
    }

    /// Пише rail.geojson, water.geojson, terminals_osm.geojson і ATTRIBUTION_rail_water.md.
    pub fn write_dir(&self, dir: &Path, source_name: &str) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(
            dir.join("rail.geojson"),
            serde_json::to_string(&self.rail_geojson())?,
        )?;
        std::fs::write(
            dir.join("water.geojson"),
            serde_json::to_string(&self.water_geojson())?,
        )?;
        std::fs::write(
            dir.join("terminals_osm.geojson"),
            serde_json::to_string_pretty(&self.terminals_geojson())?,
        )?;
        let notice = format!(
            "# Джерела й ліцензії: залізниці, водні шляхи, точки перевантаження\n\n{}\n\nВихідний файл: `{source_name}`.\n\n\
             `rail.geojson`, `water.geojson` і `terminals_osm.geojson` — похідна база даних від OpenStreetMap (ODbL 1.0, share-alike).\n\n\
             Висоти контактного проводу, габарити наближення будівель, глибини й підмостові габарити в OSM здебільшого відсутні — \
             їх надає власник інфраструктури (залізниця, адміністрація водних шляхів). Станції, порти й крани з OSM — лише кандидати \
             на перевантаження, їхнє обладнання треба підтвердити.\n",
            attribution::OSM
        );
        std::fs::write(dir.join("ATTRIBUTION_rail_water.md"), notice)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<osm version="0.6">
  <node id="1" lat="50.00" lon="30.00"/>
  <node id="2" lat="50.00" lon="30.10"/>
  <node id="3" lat="50.00" lon="30.20"/>
  <node id="4" lat="49.95" lon="30.05"/>
  <node id="5" lat="50.05" lon="30.05"/>
  <node id="6" lat="49.95" lon="30.15"/>
  <node id="7" lat="50.05" lon="30.15"/>
  <node id="8" lat="50.10" lon="30.00"/>
  <node id="9" lat="50.10" lon="30.20"/>
  <node id="10" lat="50.001" lon="30.002"><tag k="railway" v="station"/><tag k="name" v="Тестова"/></node>
  <node id="11" lat="50.0015" lon="30.0025"><tag k="man_made" v="crane"/></node>
  <node id="12" lat="50.10" lon="30.10"><tag k="waterway" v="lock_gate"/></node>
  <way id="100"><nd ref="1"/><nd ref="2"/><nd ref="3"/><tag k="railway" v="rail"/><tag k="gauge" v="1520"/><tag k="electrified" v="contact_line"/><tag k="voltage" v="25000"/><tag k="name" v="Тестова лінія"/></way>
  <way id="101"><nd ref="4"/><nd ref="5"/><tag k="power" v="line"/><tag k="voltage" v="330000"/></way>
  <way id="102"><nd ref="6"/><nd ref="7"/><tag k="highway" v="primary"/><tag k="bridge" v="yes"/><tag k="layer" v="1"/></way>
  <way id="103"><nd ref="8"/><nd ref="12"/><nd ref="9"/><tag k="waterway" v="river"/><tag k="name" v="Тестова ріка"/><tag k="CEMT" v="IV"/><tag k="maxdraught" v="2.5"/></way>
  <way id="104"><nd ref="8"/><nd ref="9"/><tag k="waterway" v="river"/><tag k="name" v="Мала ріка"/></way>
</osm>"#;

    #[test]
    fn imports_rail_water_crossings_and_candidates() {
        let dir = std::env::temp_dir().join(format!("ot-modes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mini_modes.osm");
        std::fs::write(&path, XML).unwrap();
        let o = ModesImportOptions::new(BBox {
            south: 49.9,
            west: 29.9,
            north: 50.2,
            east: 30.3,
        });
        let m = import_modes_file(&path, &o).unwrap();
        assert_eq!(m.stats.rail_ways, 1);
        assert_eq!(m.stats.power_line_crossings_rail, 1);
        assert_eq!(m.stats.bridges_over_rail, 1);
        // судноплавна лише ріка з CEMT; шлюз за lock_gate
        assert_eq!(m.stats.water_ways, 1);
        assert_eq!(m.stats.locks, 1);
        assert_eq!(m.terminals.len(), 1);
        assert_eq!(m.terminals[0].equipment.len(), 1);
        assert!(!m.terminals[0].verified);
        // результат читається графом залізниці й водних шляхів
        let text = serde_json::to_string(&m.rail_geojson()).unwrap();
        let g = crate::rail::RailNetwork::from_features(&crate::geojson::parse(&text).unwrap().0);
        let ov: Vec<_> = g
            .edges
            .iter()
            .flat_map(|e| e.attrs.overhead.iter())
            .collect();
        assert!(ov
            .iter()
            .any(|i| i.kind == OverheadKind::PowerLine && i.voltage_kv == Some(330.0)));
        assert!(ov.iter().any(|i| i.kind == OverheadKind::Bridge));
        assert!(g
            .edges
            .iter()
            .all(|e| e.attrs.electrified && e.attrs.gauge_mm == Some(1520)));
        let all = import_modes_file(
            &path,
            &ModesImportOptions {
                all_rivers: true,
                ..o.clone()
            },
        )
        .unwrap();
        assert_eq!(all.stats.water_ways, 2);
        m.write_dir(&dir.join("out"), "mini_modes.osm").unwrap();
        assert!(dir.join("out/ATTRIBUTION_rail_water.md").exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
