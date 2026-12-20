//! Імпорт OpenStreetMap в офлайн-формат системи (GeoJSON доріг і орієнтирів).
//!
//! Читає `.osm.pbf` (наприклад, витяг Geofabrik для України) або `.osm` (XML), бере лише ділянку
//! в межах [`BBox`] і для кожного відрізка дороги між перехрестями зберігає те, що важливо для
//! негабариту: обмеження висоти, ширини, маси й навантаження на вісь, мости й тунелі, покриття,
//! одностороній рух, заборону для вантажівок, залізничні переїзди. Додатково обчислює:
//!
//! * де дорога перетинає ЛЕП, контактну мережу трамвая чи залізниці (висота дротів в OSM майже
//!   ніколи не вказана — така ділянка позначається для заміру лідаром);
//! * де дорога проходить **під** мостом чи шляхопроводом без вказаної висоти;
//! * орієнтири для навігації без GPS (опори ЛЕП, щогли, ліхтарі) — для звірки скану лідара.
//!
//! Файл має бути впорядкований як звичайні витяги (спершу всі точки, потім лінії).

use crate::attribution;
use crate::bbox::BBox;
use crate::geojson::parse_measure;
use ot_core::geo::segments_intersect;
use ot_core::{Error, LatLon, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Класи доріг за замовчуванням: усе, чим може проїхати вантажівка, без стежок і доріжок.
pub const DEFAULT_CLASSES: &[&str] = &[
    "motorway",
    "motorway_link",
    "trunk",
    "trunk_link",
    "primary",
    "primary_link",
    "secondary",
    "secondary_link",
    "tertiary",
    "tertiary_link",
    "unclassified",
    "residential",
    "living_street",
    "road",
];

#[derive(Clone, Debug)]
pub struct ImportOptions {
    pub bbox: BBox,
    pub classes: Vec<String>,
    /// Залишити лише найбільшу зв'язну частину мережі (уламки на краю ділянки маршрутизації не допомагають).
    pub largest_component_only: bool,
    /// Назва регіону для дозволів (якщо вся ділянка в одній області).
    pub region: Option<String>,
    pub landmarks: bool,
    /// Межі областей (`boundary=administrative`, `admin_level`) для поля `region` кожної дороги.
    /// Потребує ще двох проходів файлу.
    pub admin_level: Option<u8>,
    /// Рови, канави, насипи, струмки, окопи, огорожі, болота — для під'їзду поза дорогою (`terrain.geojson`).
    pub terrain: bool,
}

impl ImportOptions {
    pub fn new(bbox: BBox) -> Self {
        Self {
            bbox,
            classes: DEFAULT_CLASSES.iter().map(|s| s.to_string()).collect(),
            largest_component_only: true,
            region: None,
            landmarks: true,
            admin_level: Some(4),
            terrain: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ImportStats {
    pub nodes_in_bbox: usize,
    pub road_ways: usize,
    pub segments: usize,
    pub segments_dropped_small_components: usize,
    pub bridges: usize,
    pub with_maxheight: usize,
    pub with_maxweight: usize,
    pub rail_crossings: usize,
    pub wire_crossings: usize,
    pub under_structures: usize,
    pub hgv_forbidden: usize,
    pub landmarks: usize,
    pub terrain_features: usize,
    pub regions: Vec<String>,
    pub length_km: f64,
    pub by_class: BTreeMap<String, usize>,
}

/// Відрізок дороги між перехрестями з атрибутами для негабариту.
#[derive(Clone, Debug, Serialize)]
pub struct RoadSegment {
    pub way_id: i64,
    pub geometry: Vec<LatLon>,
    pub highway: String,
    pub name: Option<String>,
    pub reference: Option<String>,
    pub max_height_m: Option<f64>,
    pub max_width_m: Option<f64>,
    pub max_weight_t: Option<f64>,
    pub max_axle_t: Option<f64>,
    pub bridge: bool,
    pub tunnel: bool,
    pub surface: Option<String>,
    pub oneway: bool,
    pub hgv_forbidden: bool,
    pub rail_crossing: bool,
    pub power_line_crossing: bool,
    pub under_structure: bool,
    pub layer: i32,
    pub region: Option<String>,
    /// Що нависає над дорогою без відомої висоти: антидронова сітка тощо.
    pub overhead: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Landmark {
    pub id: i64,
    pub at: LatLon,
    pub kind: String,
}

/// Перешкода поза дорогою з OSM: рів, насип, струмок, окоп, огорожа (лінії) або болото, водойма (полігон).
#[derive(Clone, Debug, Serialize)]
pub struct TerrainFeature {
    pub way_id: i64,
    pub kind: String,
    pub parts: Vec<Vec<LatLon>>,
    pub area: bool,
}

#[derive(Debug, Default)]
pub struct ImportResult {
    pub roads: Vec<RoadSegment>,
    pub landmarks: Vec<Landmark>,
    pub terrain: Vec<TerrainFeature>,
    pub stats: ImportStats,
    pub region: Option<String>,
}

// ---------- читання елементів ----------

/// Елемент OSM, який бачить імпортер. Теги точок передаються лише для точок з тегами.
pub enum Element<'a> {
    Node {
        id: i64,
        lat: f64,
        lon: f64,
        tags: &'a [(String, String)],
    },
    Way {
        id: i64,
        refs: &'a [i64],
        tags: &'a [(String, String)],
    },
    /// Відношення; з членів беруться лише лінії: (id лінії, роль «outer» чи інша).
    Relation {
        id: i64,
        ways: &'a [(i64, bool)],
        tags: &'a [(String, String)],
    },
}

fn read_pbf(path: &Path, f: &mut dyn FnMut(Element)) -> Result<()> {
    use osmpbf::{Element as E, ElementReader};
    let reader = ElementReader::from_path(path)
        .map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut refs: Vec<i64> = Vec::new();
    let mut members: Vec<(i64, bool)> = Vec::new();
    reader
        .for_each(|el| match el {
            E::Node(n) => {
                tags.clear();
                tags.extend(n.tags().map(|(k, v)| (k.to_string(), v.to_string())));
                f(Element::Node {
                    id: n.id(),
                    lat: n.lat(),
                    lon: n.lon(),
                    tags: &tags,
                });
            }
            E::DenseNode(n) => {
                tags.clear();
                tags.extend(n.tags().map(|(k, v)| (k.to_string(), v.to_string())));
                f(Element::Node {
                    id: n.id(),
                    lat: n.lat(),
                    lon: n.lon(),
                    tags: &tags,
                });
            }
            E::Way(w) => {
                tags.clear();
                tags.extend(w.tags().map(|(k, v)| (k.to_string(), v.to_string())));
                refs.clear();
                refs.extend(w.refs());
                f(Element::Way {
                    id: w.id(),
                    refs: &refs,
                    tags: &tags,
                });
            }
            E::Relation(rel) => {
                tags.clear();
                tags.extend(rel.tags().map(|(k, v)| (k.to_string(), v.to_string())));
                members.clear();
                members.extend(
                    rel.members()
                        .filter(|m| m.member_type == osmpbf::RelMemberType::Way)
                        .map(|m| (m.member_id, m.role().unwrap_or("") != "inner")),
                );
                f(Element::Relation {
                    id: rel.id(),
                    ways: &members,
                    tags: &tags,
                });
            }
        })
        .map_err(|e| Error::invalid(format!("{}: {e}", path.display())))
}

fn read_xml<R: std::io::BufRead>(src: R, f: &mut dyn FnMut(Element)) -> Result<()> {
    use quick_xml::events::{BytesStart, Event};
    let mut r = quick_xml::Reader::from_reader(src);
    let mut buf = Vec::new();
    // поточний елемент: 0 — немає, 1 — node, 2 — way
    let mut kind = 0u8;
    let (mut id, mut lat, mut lon) = (0i64, 0f64, 0f64);
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut refs: Vec<i64> = Vec::new();
    let mut members: Vec<(i64, bool)> = Vec::new();
    let attr = |e: &BytesStart, name: &str| -> Option<String> {
        e.attributes()
            .flatten()
            .find(|a| a.key.as_ref() == name)
            .and_then(|a| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
    };
    let xerr = |e: quick_xml::Error| Error::invalid(format!("OSM XML: {e}"));
    loop {
        let ev = r.read_event_into(&mut buf).map_err(xerr)?;
        let (start, empty) = match &ev {
            Event::Start(e) => (Some(e.clone()), false),
            Event::Empty(e) => (Some(e.clone()), true),
            _ => (None, false),
        };
        if let Some(e) = start {
            match e.name().as_ref() {
                "node" | "way" | "relation" => {
                    kind = match e.name().as_ref() {
                        "node" => 1,
                        "way" => 2,
                        _ => 3,
                    };
                    id = attr(&e, "id")
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| Error::invalid("OSM XML: елемент без id"))?;
                    if kind == 1 {
                        lat = attr(&e, "lat")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(f64::NAN);
                        lon = attr(&e, "lon")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(f64::NAN);
                    }
                    tags.clear();
                    refs.clear();
                    members.clear();
                }
                "tag" if kind != 0 => {
                    if let (Some(k), Some(v)) = (attr(&e, "k"), attr(&e, "v")) {
                        tags.push((k, v));
                    }
                }
                "nd" if kind == 2 => {
                    if let Some(r) = attr(&e, "ref").and_then(|v| v.parse().ok()) {
                        refs.push(r);
                    }
                }
                "member" if kind == 3 && attr(&e, "type").as_deref() == Some("way") => {
                    if let Some(r) = attr(&e, "ref").and_then(|v| v.parse().ok()) {
                        members.push((r, attr(&e, "role").as_deref() != Some("inner")));
                    }
                }
                _ => {}
            }
            let closes_now = empty && matches!(e.name().as_ref(), "node" | "way" | "relation");
            if closes_now {
                emit(kind, id, lat, lon, &tags, &refs, &members, f);
                kind = 0;
            }
        } else if let Event::End(e) = &ev {
            if matches!(e.name().as_ref(), "node" | "way" | "relation") {
                emit(kind, id, lat, lon, &tags, &refs, &members, f);
                kind = 0;
            }
        } else if let Event::Eof = ev {
            break;
        }
        buf.clear();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit(
    kind: u8,
    id: i64,
    lat: f64,
    lon: f64,
    tags: &[(String, String)],
    refs: &[i64],
    members: &[(i64, bool)],
    f: &mut dyn FnMut(Element),
) {
    match kind {
        1 if lat.is_finite() && lon.is_finite() => f(Element::Node { id, lat, lon, tags }),
        2 => f(Element::Way { id, refs, tags }),
        3 => f(Element::Relation {
            id,
            ways: members,
            tags,
        }),
        _ => {}
    }
}

/// Прочитати файл OSM за розширенням (`.pbf` — PBF, інше — XML).
pub fn read_file(path: &Path, f: &mut dyn FnMut(Element)) -> Result<()> {
    let name = path.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".pbf") {
        read_pbf(path, f)
    } else {
        let file = std::fs::File::open(path)?;
        read_xml(std::io::BufReader::new(file), f)
    }
}

// ---------- імпорт ----------

fn tag<'a>(tags: &'a [(String, String)], k: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(kk, _)| kk == k)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some(v) if !matches!(v, "no" | "false" | "0"))
}

/// Число з тегу OSM; "none", "default", "below_default" тощо — невідомо.
fn measure(tags: &[(String, String)], keys: &[&str]) -> Option<f64> {
    keys.iter()
        .filter_map(|k| tag(tags, k))
        .filter_map(parse_measure)
        .filter(|v| *v > 0.0)
        .reduce(f64::min)
}

#[derive(Clone, Copy, PartialEq)]
enum Overhead {
    /// ЛЕП або контактна мережа: перетин рахується й у спільній точці (переїзд під контактною мережею).
    Wire,
    /// Міст/шляхопровід: перетин без спільної точки (дорога проходить під ним).
    Bridge { layer: i32 },
}

struct WayRec {
    id: i64,
    refs: Vec<i64>,
    tags: Vec<(String, String)>,
}

#[derive(Default)]
struct Collector {
    /// (id, широта·1e7, довгота·1e7) точок у межах ділянки.
    nodes: Vec<(i64, i32, i32)>,
    sorted: bool,
    /// Точкові обмеження: id → (переїзд, висота).
    node_flags: HashMap<i64, (bool, Option<f64>)>,
    landmarks: Vec<Landmark>,
    roads: Vec<WayRec>,
    terrain: Vec<(i64, Vec<i64>, &'static str, bool)>,
    overhead: Vec<(Vec<i64>, Overhead)>,
    road_ways: usize,
    /// Межі областей: точки (будь-де, не лише в ділянці), лінії, відношення.
    boundary_nodes: std::collections::HashSet<i64>,
    boundary_coords: HashMap<i64, LatLon>,
    boundary_ways: HashMap<i64, Vec<i64>>,
    boundary_rels: Vec<(String, Vec<(i64, bool)>)>,
}

impl Collector {
    fn coord(&self, id: i64) -> Option<LatLon> {
        let i = self.nodes.binary_search_by_key(&id, |n| n.0).ok()?;
        let n = self.nodes[i];
        Some(LatLon::new(n.1 as f64 * 1e-7, n.2 as f64 * 1e-7))
    }

    fn ensure_sorted(&mut self) {
        if !self.sorted {
            if !self.nodes.windows(2).all(|w| w[0].0 < w[1].0) {
                self.nodes.sort_unstable_by_key(|n| n.0);
                self.nodes.dedup_by_key(|n| n.0);
            }
            self.sorted = true;
        }
    }
}

fn landmark_kind(tags: &[(String, String)]) -> Option<&'static str> {
    match (
        tag(tags, "power"),
        tag(tags, "man_made"),
        tag(tags, "highway"),
    ) {
        (Some("tower"), _, _) => Some("опора ЛЕП"),
        (Some("pole"), _, _) => Some("стовп ЛЕП"),
        (Some("portal") | Some("catenary_mast"), _, _) => Some("опора контактної мережі"),
        (_, Some("mast") | Some("communications_tower"), _) => Some("щогла"),
        (_, Some("tower") | Some("water_tower") | Some("chimney"), _) => Some("вежа / труба"),
        (_, _, Some("street_lamp")) => Some("ліхтар"),
        _ => None,
    }
}

/// Перешкоди поза дорогою: (вид, полігон?). Насип чи виїмка під самою дорогою — не перешкода.
fn terrain_kind(tags: &[(String, String)], closed: bool) -> Option<(&'static str, bool)> {
    let road = tag(tags, "highway").is_some() || tag(tags, "railway").is_some();
    if let Some(w) = tag(tags, "waterway") {
        return match w {
            "ditch" | "drain" => Some(("рів / канава", false)),
            "canal" => Some(("канал", false)),
            "stream" | "river" | "brook" => Some(("річка / струмок", false)),
            _ => None,
        };
    }
    if matches!(tag(tags, "military"), Some("trench"))
        || matches!(tag(tags, "historic"), Some("trench"))
    {
        return Some(("окоп / траншея", false));
    }
    if let Some(b) = tag(tags, "barrier") {
        return match b {
            "ditch" => Some(("рів / канава", false)),
            "tank_trap" | "dragons_teeth" => Some(("протитанкові загородження", false)),
            "fence" | "wall" | "city_wall" | "retaining_wall" => Some(("огорожа / стіна", false)),
            "hedge" => Some(("жива огорожа", false)),
            _ => None,
        };
    }
    if !road {
        match tag(tags, "man_made") {
            Some("embankment") => return Some(("насип", false)),
            Some("dyke") => return Some(("дамба / вал", false)),
            _ => {}
        }
        if yes(tag(tags, "embankment")) {
            return Some(("насип", false));
        }
        if yes(tag(tags, "cutting")) {
            return Some(("виїмка", false));
        }
    }
    if closed && !road {
        if tag(tags, "natural") == Some("wetland") {
            return Some(("болото (OSM)", true));
        }
        if tag(tags, "natural") == Some("water")
            || matches!(tag(tags, "landuse"), Some("reservoir" | "basin"))
        {
            return Some(("водойма (OSM)", true));
        }
    }
    None
}

/// Назва перешкоди «сітка над дорогою» у звітах.
pub const OVERHEAD_NET: &str = "антидронова сітка над дорогою";

/// Дорога, накрита сіткою. Усталеного тегу OSM немає, тому приймаємо кілька варіантів:
/// `covered=net`, `covered=yes` + `material=net`, `anti_drone_net=yes`, `drone_net=yes`.
/// Такі сітки в OSM трапляються рідко: головне джерело — власні позначки (`--overhead-marks`).
fn overhead_net(tags: &[(String, String)]) -> bool {
    let net = |v: Option<&str>| matches!(v, Some("net" | "netting" | "mesh"));
    net(tag(tags, "covered"))
        || (yes(tag(tags, "covered")) && net(tag(tags, "material")))
        || yes(tag(tags, "anti_drone_net"))
        || yes(tag(tags, "drone_net"))
}

fn wire_kind(tags: &[(String, String)]) -> bool {
    if matches!(tag(tags, "power"), Some("line" | "minor_line")) {
        return true;
    }
    let rail = tag(tags, "railway");
    if matches!(rail, Some("tram" | "light_rail")) && tag(tags, "electrified") != Some("no") {
        return !yes(tag(tags, "tunnel"));
    }
    matches!(rail, Some("rail" | "narrow_gauge"))
        && matches!(tag(tags, "electrified"), Some("contact_line" | "yes"))
        && !yes(tag(tags, "tunnel"))
}

fn layer(tags: &[(String, String)]) -> i32 {
    tag(tags, "layer")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or(0)
}

/// Імпорт з файлу.
pub fn import_file(path: &Path, opts: &ImportOptions) -> Result<ImportResult> {
    import_with(&mut |f| read_file(path, f), opts)
}

/// Імпорт з тексту OSM XML (для тестів і невеликих вирізок).
pub fn import_xml_str(text: &str, opts: &ImportOptions) -> Result<ImportResult> {
    import_with(&mut |f| read_xml(text.as_bytes(), f), opts)
}

type Pass<'a> = dyn FnMut(&mut dyn FnMut(Element)) -> Result<()> + 'a;

fn import_with(read: &mut Pass, opts: &ImportOptions) -> Result<ImportResult> {
    let mut c = Collector::default();
    if let Some(level) = opts.admin_level {
        // 1-й прохід: відношення меж областей; 2-й: їхні лінії (точки потрібні й поза ділянкою)
        let lv = level.to_string();
        read(&mut |el| {
            if let Element::Relation { ways, tags, .. } = el {
                if tag(tags, "boundary") == Some("administrative")
                    && tag(tags, "admin_level") == Some(lv.as_str())
                {
                    if let Some(n) = tag(tags, "name:uk").or(tag(tags, "name")) {
                        c.boundary_rels.push((n.to_string(), ways.to_vec()));
                    }
                }
            }
        })?;
        if !c.boundary_rels.is_empty() {
            let wanted: std::collections::HashSet<i64> = c
                .boundary_rels
                .iter()
                .flat_map(|r| r.1.iter().map(|w| w.0))
                .collect();
            read(&mut |el| {
                if let Element::Way { id, refs, .. } = el {
                    if wanted.contains(&id) {
                        c.boundary_nodes.extend(refs.iter().copied());
                        c.boundary_ways.insert(id, refs.to_vec());
                    }
                }
            })?;
        }
    }
    read(&mut |el| collect(&mut c, el, opts))?;
    finish(c, opts)
}

fn collect(c: &mut Collector, el: Element, opts: &ImportOptions) {
    match el {
        Element::Relation { .. } => {}
        Element::Node { id, lat, lon, tags } => {
            let p = LatLon::new(lat, lon);
            if c.boundary_nodes.contains(&id) {
                c.boundary_coords.insert(id, p);
            }
            if !opts.bbox.contains(&p) {
                return;
            }
            if let Some(last) = c.nodes.last() {
                if last.0 >= id {
                    c.sorted = false;
                }
            } else {
                c.sorted = true;
            }
            c.nodes
                .push((id, (lat * 1e7).round() as i32, (lon * 1e7).round() as i32));
            if tags.is_empty() {
                return;
            }
            let crossing = tag(tags, "railway") == Some("level_crossing");
            let h = measure(tags, &["maxheight:physical", "maxheight"]);
            if crossing || h.is_some() {
                c.node_flags.insert(id, (crossing, h));
            }
            if opts.landmarks {
                if let Some(k) = landmark_kind(tags) {
                    c.landmarks.push(Landmark {
                        id,
                        at: p,
                        kind: k.into(),
                    });
                }
            }
        }
        Element::Way { id, refs, tags } => {
            if refs.len() < 2 {
                return;
            }
            c.ensure_sorted();
            let hw = tag(tags, "highway");
            let is_road =
                hw.is_some_and(|h| opts.classes.iter().any(|c| c == h)) && !yes(tag(tags, "area"));
            let is_bridge = yes(tag(tags, "bridge"))
                && (hw.is_some() || tag(tags, "railway").is_some())
                && !matches!(tag(tags, "bridge"), Some("no"));
            if is_bridge {
                // міст будь-якої дороги чи залізниці над іншими дорогами
                let l = if tags.iter().any(|(k, _)| k == "layer") {
                    layer(tags)
                } else {
                    1
                };
                c.overhead
                    .push((refs.to_vec(), Overhead::Bridge { layer: l }));
            }
            if wire_kind(tags) {
                c.overhead.push((refs.to_vec(), Overhead::Wire));
            }
            if opts.terrain {
                let closed = refs.len() >= 4 && refs.first() == refs.last();
                if let Some((kind, area)) = terrain_kind(tags, closed) {
                    c.terrain.push((id, refs.to_vec(), kind, area));
                }
            }
            if is_road {
                c.road_ways += 1;
                let keep = [
                    "highway",
                    "name",
                    "name:uk",
                    "ref",
                    "maxheight",
                    "maxheight:physical",
                    "maxwidth",
                    "maxwidth:physical",
                    "maxweight",
                    "maxweight:hgv",
                    "maxaxleload",
                    "bridge",
                    "tunnel",
                    "covered",
                    "material",
                    "anti_drone_net",
                    "drone_net",
                    "surface",
                    "oneway",
                    "junction",
                    "layer",
                    "trolley_wire",
                    "hgv",
                    "access",
                    "motor_vehicle",
                ];
                c.roads.push(WayRec {
                    id,
                    refs: refs.to_vec(),
                    tags: tags
                        .iter()
                        .filter(|(k, _)| keep.contains(&k.as_str()))
                        .cloned()
                        .collect(),
                });
            }
        }
    }
}

struct Seg {
    way: usize,
    nodes: Vec<i64>,
    pts: Vec<LatLon>,
    rail_crossing: bool,
    node_height: Option<f64>,
    wire: bool,
    under: bool,
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn finish(mut c: Collector, opts: &ImportOptions) -> Result<ImportResult> {
    c.ensure_sorted();
    let mut stats = ImportStats {
        nodes_in_bbox: c.nodes.len(),
        road_ways: c.road_ways,
        ..Default::default()
    };
    // скільки разів точка трапляється в дорогах (кінці — двічі) — перехрестя мають ≥ 2
    let mut usage: HashMap<i64, u32> = HashMap::new();
    for w in &c.roads {
        for (i, r) in w.refs.iter().enumerate() {
            let k = if i == 0 || i + 1 == w.refs.len() {
                2
            } else {
                1
            };
            *usage.entry(*r).or_default() += k;
        }
    }
    // розрізаємо на відрізки між перехрестями; частини поза ділянкою відкидаємо
    let mut segs: Vec<Seg> = Vec::new();
    for (wi, w) in c.roads.iter().enumerate() {
        let mut cur_n: Vec<i64> = Vec::new();
        let mut cur_p: Vec<LatLon> = Vec::new();
        let flush = |n: &mut Vec<i64>, p: &mut Vec<LatLon>, segs: &mut Vec<Seg>| {
            if n.len() >= 2 {
                segs.push(Seg {
                    way: wi,
                    nodes: std::mem::take(n),
                    pts: std::mem::take(p),
                    rail_crossing: false,
                    node_height: None,
                    wire: false,
                    under: false,
                });
            } else {
                n.clear();
                p.clear();
            }
        };
        for (i, r) in w.refs.iter().enumerate() {
            match c.coord(*r) {
                Some(p) => {
                    cur_n.push(*r);
                    cur_p.push(p);
                    let split = i + 1 < w.refs.len()
                        && cur_n.len() >= 2
                        && (usage.get(r).copied().unwrap_or(0) >= 2
                            || c.node_flags.contains_key(r));
                    if split {
                        flush(&mut cur_n, &mut cur_p, &mut segs);
                        cur_n.push(*r);
                        cur_p.push(p);
                    }
                }
                None => flush(&mut cur_n, &mut cur_p, &mut segs),
            }
        }
        flush(&mut cur_n, &mut cur_p, &mut segs);
    }
    // точкові обмеження (переїзди, обмежувачі висоти) — на відрізок, що містить точку
    // (точка на межі двох відрізків належить першому)
    let mut seen_flag: HashMap<i64, usize> = HashMap::new();
    for (si, s) in segs.iter_mut().enumerate() {
        for n in &s.nodes {
            if let Some((crossing, h)) = c.node_flags.get(n) {
                if seen_flag.get(n).is_some_and(|&o| o != si) {
                    continue;
                }
                seen_flag.insert(*n, si);
                s.rail_crossing |= *crossing;
                if let Some(h) = h {
                    s.node_height = Some(s.node_height.map_or(*h, |x: f64| x.min(*h)));
                }
            }
        }
    }
    // найбільша зв'язна частина
    if opts.largest_component_only && !segs.is_empty() {
        let mut idx: HashMap<i64, usize> = HashMap::new();
        let mut parent: Vec<usize> = Vec::new();
        let mut id_of = |n: i64, parent: &mut Vec<usize>| -> usize {
            *idx.entry(n).or_insert_with(|| {
                parent.push(parent.len());
                parent.len() - 1
            })
        };
        let ends: Vec<(usize, usize)> = segs
            .iter()
            .map(|s| {
                let a = id_of(s.nodes[0], &mut parent);
                let b = id_of(*s.nodes.last().expect("≥2"), &mut parent);
                (a, b)
            })
            .collect();
        for &(a, b) in &ends {
            let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
            if ra != rb {
                parent[ra] = rb;
            }
        }
        let mut size: HashMap<usize, usize> = HashMap::new();
        for &(a, _) in &ends {
            *size.entry(find(&mut parent, a)).or_default() += 1;
        }
        let best = size
            .iter()
            .max_by_key(|(_, n)| **n)
            .map(|(r, _)| *r)
            .expect("непорожньо");
        let before = segs.len();
        let keep: Vec<bool> = ends
            .iter()
            .map(|&(a, _)| find(&mut parent, a) == best)
            .collect();
        let mut k = keep.into_iter();
        segs.retain(|_| k.next().unwrap_or(false));
        stats.segments_dropped_small_components = before - segs.len();
    }
    // просторовий індекс шматків доріг
    const CELL: f64 = 0.005;
    let cell = |p: &LatLon| ((p.lat / CELL).floor() as i64, (p.lon / CELL).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<(usize, usize)>> = HashMap::new();
    for (si, s) in segs.iter().enumerate() {
        for k in 0..s.pts.len() - 1 {
            let (a, b) = (cell(&s.pts[k]), cell(&s.pts[k + 1]));
            for y in a.0.min(b.0)..=a.0.max(b.0) {
                for x in a.1.min(b.1)..=a.1.max(b.1) {
                    grid.entry((y, x)).or_default().push((si, k));
                }
            }
        }
    }
    let road_layer: Vec<i32> = segs.iter().map(|s| layer(&c.roads[s.way].tags)).collect();
    let road_is_bridge: Vec<bool> = segs
        .iter()
        .map(|s| yes(tag(&c.roads[s.way].tags, "bridge")))
        .collect();
    let road_is_tunnel: Vec<bool> = segs
        .iter()
        .map(|s| yes(tag(&c.roads[s.way].tags, "tunnel")))
        .collect();
    let pt = |p: &LatLon| (p.lon, p.lat);
    for (refs, kind) in &c.overhead {
        // точки поза ділянкою розривають лінію (не з'єднуємо далекі точки навпростець)
        let line: Vec<Option<(i64, LatLon)>> =
            refs.iter().map(|r| c.coord(*r).map(|p| (*r, p))).collect();
        for w in line.windows(2) {
            let (Some((na, pa)), Some((nb, pb))) = (w[0], w[1]) else {
                continue;
            };
            // прольоти ЛЕП і мости коротші за 5 км; довший відрізок — помилка даних
            if pa.haversine_m(&pb) > 5_000.0 {
                continue;
            }
            let (ca, cb) = (cell(&pa), cell(&pb));
            let mut tested: std::collections::HashSet<(usize, usize)> =
                std::collections::HashSet::new();
            for y in ca.0.min(cb.0)..=ca.0.max(cb.0) {
                for x in ca.1.min(cb.1)..=ca.1.max(cb.1) {
                    let Some(list) = grid.get(&(y, x)) else {
                        continue;
                    };
                    for &(si, k) in list {
                        if !tested.insert((si, k)) {
                            continue;
                        }
                        let s = &segs[si];
                        let (ra, rb) = (s.nodes[k], s.nodes[k + 1]);
                        let shared = ra == na || ra == nb || rb == na || rb == nb;
                        match kind {
                            Overhead::Wire => {
                                if road_is_tunnel[si] {
                                    continue;
                                }
                            }
                            Overhead::Bridge { layer } => {
                                if shared
                                    || road_is_bridge[si]
                                    || road_is_tunnel[si]
                                    || *layer <= road_layer[si]
                                {
                                    continue;
                                }
                            }
                        }
                        if segments_intersect(pt(&s.pts[k]), pt(&s.pts[k + 1]), pt(&pa), pt(&pb)) {
                            let s = &mut segs[si];
                            match kind {
                                Overhead::Wire => s.wire = true,
                                Overhead::Bridge { .. } => s.under = true,
                            }
                        }
                    }
                }
            }
        }
    }
    let regions = regions::Regions::build(&c);
    stats.regions = regions.names();
    // атрибути відрізків
    let mut roads = Vec::with_capacity(segs.len());
    for s in segs {
        let t = &c.roads[s.way].tags;
        let highway = tag(t, "highway").unwrap_or("road").to_string();
        let oneway_tag = tag(t, "oneway");
        let implied = highway == "motorway" || tag(t, "junction") == Some("roundabout");
        let reverse = matches!(oneway_tag, Some("-1" | "reverse"));
        let oneway = reverse
            || matches!(oneway_tag, Some("yes" | "true" | "1"))
            || (implied && oneway_tag != Some("no"));
        let (mut pts, mut _nodes) = (s.pts, s.nodes);
        if reverse {
            pts.reverse();
            _nodes.reverse();
        }
        let hgv = tag(t, "hgv");
        let access_no = matches!(tag(t, "access"), Some("no" | "private"))
            || matches!(tag(t, "motor_vehicle"), Some("no" | "private"));
        let hgv_forbidden = matches!(hgv, Some("no"))
            || (access_no && !matches!(hgv, Some("yes" | "designated" | "permissive")));
        let mut max_height_m = measure(t, &["maxheight:physical", "maxheight"]);
        if let Some(h) = s.node_height {
            max_height_m = Some(max_height_m.map_or(h, |x| x.min(h)));
        }
        let net = overhead_net(t);
        let tunnel = yes(tag(t, "tunnel")) || (yes(tag(t, "covered")) && !net);
        let seg = RoadSegment {
            way_id: c.roads[s.way].id,
            highway,
            name: tag(t, "name:uk").or(tag(t, "name")).map(String::from),
            reference: tag(t, "ref").map(String::from),
            max_height_m,
            max_width_m: measure(t, &["maxwidth:physical", "maxwidth"]),
            max_weight_t: measure(t, &["maxweight:hgv", "maxweight"]),
            max_axle_t: measure(t, &["maxaxleload"]),
            bridge: yes(tag(t, "bridge")),
            tunnel,
            surface: tag(t, "surface").map(String::from),
            oneway,
            hgv_forbidden,
            rail_crossing: s.rail_crossing,
            power_line_crossing: s.wire || yes(tag(t, "trolley_wire")),
            under_structure: s.under,
            layer: layer(t),
            overhead: net.then(|| OVERHEAD_NET.to_string()),
            region: regions
                .at(&pts[pts.len() / 2])
                .map(String::from)
                .or_else(|| opts.region.clone()),
            geometry: pts,
        };
        stats.length_km += ot_core::geo::polyline_length_m(&seg.geometry) / 1000.0;
        stats.bridges += seg.bridge as usize;
        stats.with_maxheight += seg.max_height_m.is_some() as usize;
        stats.with_maxweight += seg.max_weight_t.is_some() as usize;
        stats.rail_crossings += seg.rail_crossing as usize;
        stats.wire_crossings += seg.power_line_crossing as usize;
        stats.under_structures += seg.under_structure as usize;
        stats.hgv_forbidden += seg.hgv_forbidden as usize;
        *stats.by_class.entry(seg.highway.clone()).or_default() += 1;
        roads.push(seg);
    }
    stats.segments = roads.len();
    stats.length_km = (stats.length_km * 10.0).round() / 10.0;
    stats.landmarks = c.landmarks.len();
    let terrain = terrain_features(&c);
    stats.terrain_features = terrain.len();
    if roads.is_empty() {
        return Err(Error::NotFound(
            "у заданій ділянці немає доріг потрібних класів (перевірте межі й файл)".into(),
        ));
    }
    Ok(ImportResult {
        roads,
        landmarks: c.landmarks,
        terrain,
        stats,
        region: opts.region.clone(),
    })
}

/// Лінії обрізаються межею ділянки (лишаються шматки з відомими точками); полігони — лише цілі.
fn terrain_features(c: &Collector) -> Vec<TerrainFeature> {
    let mut out = Vec::new();
    for (id, refs, kind, area) in &c.terrain {
        let mut parts: Vec<Vec<LatLon>> = Vec::new();
        let mut cur: Vec<LatLon> = Vec::new();
        let mut complete = true;
        for r in refs {
            match c.coord(*r) {
                Some(p) => cur.push(p),
                None => {
                    complete = false;
                    if cur.len() >= 2 {
                        parts.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                }
            }
        }
        if cur.len() >= 2 {
            parts.push(cur);
        }
        if *area && !complete {
            continue;
        }
        if !parts.is_empty() {
            out.push(TerrainFeature {
                way_id: *id,
                kind: (*kind).into(),
                parts,
                area: *area,
            });
        }
    }
    out
}

fn coords(l: &[LatLon]) -> Value {
    Value::Array(
        l.iter()
            .map(|p| json!([round7(p.lon), round7(p.lat)]))
            .collect(),
    )
}

fn round7(v: f64) -> f64 {
    (v * 1e7).round() / 1e7
}

impl ImportResult {
    fn road_feature(&self, s: &RoadSegment) -> Value {
        let mut p = Map::new();
        p.insert("highway".into(), json!(s.highway));
        if let Some(n) = &s.name {
            p.insert("name".into(), json!(n));
        }
        if let Some(r) = &s.reference {
            p.insert("ref".into(), json!(r));
        }
        let mut num = |k: &str, v: Option<f64>| {
            if let Some(v) = v {
                p.insert(k.into(), json!((v * 100.0).round() / 100.0));
            }
        };
        num("max_height_m", s.max_height_m);
        num("max_width_m", s.max_width_m);
        num("max_weight_t", s.max_weight_t);
        num("max_axle_t", s.max_axle_t);
        let mut flag = |k: &str, v: bool| {
            if v {
                p.insert(k.into(), json!(true));
            }
        };
        flag("bridge", s.bridge);
        flag("tunnel", s.tunnel);
        flag("oneway", s.oneway);
        flag("hgv_forbidden", s.hgv_forbidden);
        flag("rail_crossing", s.rail_crossing);
        flag("power_line_crossing", s.power_line_crossing);
        flag("under_structure", s.under_structure);
        if let Some(v) = &s.surface {
            p.insert("surface".into(), json!(v));
        }
        if s.layer != 0 {
            p.insert("layer".into(), json!(s.layer));
        }
        if let Some(o) = &s.overhead {
            p.insert("overhead".into(), json!(o));
        }
        if let Some(r) = s.region.as_ref().or(self.region.as_ref()) {
            p.insert("region".into(), json!(r));
        }
        p.insert("source".into(), json!("OpenStreetMap"));
        p.insert("osm_way_id".into(), json!(s.way_id));
        json!({"type":"Feature","properties":p,"geometry":{"type":"LineString","coordinates":coords(&s.geometry)}})
    }

    fn landmark_feature(l: &Landmark) -> Value {
        json!({"type":"Feature","properties":{"kind":l.kind,"osm_node_id":l.id,"source":"OpenStreetMap"},
               "geometry":{"type":"Point","coordinates":[round7(l.at.lon), round7(l.at.lat)]}})
    }

    fn terrain_feature(t: &TerrainFeature) -> Value {
        let geometry = if t.area {
            json!({"type":"Polygon","coordinates":t.parts.iter().map(|p| coords(p)).collect::<Vec<_>>()})
        } else if t.parts.len() == 1 {
            json!({"type":"LineString","coordinates":coords(&t.parts[0])})
        } else {
            json!({"type":"MultiLineString","coordinates":t.parts.iter().map(|p| coords(p)).collect::<Vec<_>>()})
        };
        json!({"type":"Feature","properties":{"kind":t.kind,"osm_way_id":t.way_id,"source":"OpenStreetMap"},"geometry":geometry})
    }

    /// Рови, насипи, струмки, окопи, огорожі, болота — для під'їзду поза дорогою.
    pub fn terrain_geojson(&self) -> Value {
        let features: Vec<Value> = self.terrain.iter().map(Self::terrain_feature).collect();
        json!({"type": "FeatureCollection", "attribution": attribution::OSM, "license": "ODbL-1.0", "features": features})
    }

    /// GeoJSON доріг у форматі, який читає [`crate::RoadNetwork`] (для невеликих ділянок і тестів;
    /// великі імпорти пише потоково [`Self::write_dir`]).
    pub fn roads_geojson(&self) -> Value {
        let features: Vec<Value> = self.roads.iter().map(|s| self.road_feature(s)).collect();
        json!({"type": "FeatureCollection", "attribution": attribution::OSM, "license": "ODbL-1.0", "features": features})
    }

    /// Орієнтири для звірки скану лідара (точки).
    pub fn landmarks_geojson(&self) -> Value {
        let features: Vec<Value> = self.landmarks.iter().map(Self::landmark_feature).collect();
        json!({"type": "FeatureCollection", "attribution": attribution::OSM, "license": "ODbL-1.0", "features": features})
    }

    /// Потоковий запис FeatureCollection: по одному об'єкту, без збирання всього файлу в пам'яті.
    fn write_collection<'a>(path: &Path, items: impl Iterator<Item = Value> + 'a) -> Result<()> {
        use std::io::Write;
        let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
        write!(
            w,
            "{{\"type\":\"FeatureCollection\",\"attribution\":{},\"license\":\"ODbL-1.0\",\"features\":[",
            json!(attribution::OSM)
        )?;
        for (i, f) in items.enumerate() {
            if i > 0 {
                w.write_all(b",\n")?;
            }
            serde_json::to_writer(&mut w, &f)?;
        }
        w.write_all(b"]}\n")?;
        w.flush()?;
        Ok(())
    }

    /// Записати `roads.geojson`, `landmarks.geojson`, `terrain.geojson`, `import_stats.json` і `ATTRIBUTION.md`.
    pub fn write_dir(&self, dir: &Path, source_name: &str, bbox: &BBox) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        Self::write_collection(
            &dir.join("roads.geojson"),
            self.roads.iter().map(|s| self.road_feature(s)),
        )?;
        Self::write_collection(
            &dir.join("landmarks.geojson"),
            self.landmarks.iter().map(Self::landmark_feature),
        )?;
        Self::write_collection(
            &dir.join("terrain.geojson"),
            self.terrain.iter().map(Self::terrain_feature),
        )?;
        std::fs::write(
            dir.join("import_stats.json"),
            serde_json::to_string_pretty(&json!({
                "source": source_name,
                "bbox": bbox,
                "stats": self.stats,
                "attribution": attribution::OSM,
            }))?,
        )?;
        std::fs::write(
            dir.join("ATTRIBUTION.md"),
            attribution::data_notice(source_name, None),
        )?;
        Ok(())
    }
}

mod regions {
    //! Межі областей з відношень OSM: збирання кілець з ліній і пошук області для точки.
    use super::Collector;
    use ot_core::geo::point_in_ring;
    use ot_core::LatLon;
    use std::collections::HashMap;

    struct Region {
        name: String,
        outer: Vec<Vec<(f64, f64)>>,
        inner: Vec<Vec<(f64, f64)>>,
        bbox: (f64, f64, f64, f64),
    }

    #[derive(Default)]
    pub struct Regions {
        list: Vec<Region>,
        cache: std::cell::RefCell<HashMap<(i64, i64), Option<usize>>>,
        border: std::collections::HashSet<(i64, i64)>,
    }

    const CELL: f64 = 0.01;

    fn cell(x: f64, y: f64) -> (i64, i64) {
        ((x / CELL).floor() as i64, (y / CELL).floor() as i64)
    }

    /// Спрощення ламаної (Дуглас — Пейкер), допуск у градусах. Замкнене кільце
    /// ділиться на дві половини в найдальшій від початку точці.
    fn simplify(pts: &[(f64, f64)], tol: f64) -> Vec<(f64, f64)> {
        if pts.len() < 4 {
            return pts.to_vec();
        }
        if pts.first() == pts.last() {
            let p0 = pts[0];
            let m = (1..pts.len() - 1)
                .max_by(|&a, &b| {
                    let d = |i: usize| (pts[i].0 - p0.0).powi(2) + (pts[i].1 - p0.1).powi(2);
                    d(a).total_cmp(&d(b))
                })
                .unwrap_or(1);
            let mut a = simplify_open(&pts[..=m], tol);
            a.pop();
            a.extend(simplify_open(&pts[m..], tol));
            return a;
        }
        simplify_open(pts, tol)
    }

    fn simplify_open(pts: &[(f64, f64)], tol: f64) -> Vec<(f64, f64)> {
        if pts.len() < 3 {
            return pts.to_vec();
        }
        let mut keep = vec![false; pts.len()];
        keep[0] = true;
        keep[pts.len() - 1] = true;
        let mut stack = vec![(0usize, pts.len() - 1)];
        while let Some((a, b)) = stack.pop() {
            let (p, q) = (pts[a], pts[b]);
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let len = (dx * dx + dy * dy).sqrt().max(1e-12);
            let mut best = (0.0, 0);
            for (i, r) in pts.iter().enumerate().take(b).skip(a + 1) {
                let d = ((r.0 - p.0) * dy - (r.1 - p.1) * dx).abs() / len;
                if d > best.0 {
                    best = (d, i);
                }
            }
            if best.0 > tol {
                keep[best.1] = true;
                stack.push((a, best.1));
                stack.push((best.1, b));
            }
        }
        pts.iter()
            .zip(keep)
            .filter(|(_, k)| *k)
            .map(|(p, _)| *p)
            .collect()
    }

    /// Збирає замкнені кільця з ліній (кінці збігаються за id точок).
    fn rings(ways: Vec<Vec<i64>>) -> Vec<Vec<i64>> {
        let mut pool = ways;
        let mut out = Vec::new();
        while let Some(mut ring) = pool.pop() {
            let mut guard = 0;
            while ring.first() != ring.last() && guard < 100_000 {
                guard += 1;
                let end = *ring.last().expect("непорожнє");
                let Some(i) = pool
                    .iter()
                    .position(|w| w.first() == Some(&end) || w.last() == Some(&end))
                else {
                    break;
                };
                let mut w = pool.swap_remove(i);
                if w.first() != Some(&end) {
                    w.reverse();
                }
                ring.extend_from_slice(&w[1..]);
            }
            if ring.len() >= 4 && ring.first() == ring.last() {
                out.push(ring);
            }
        }
        out
    }

    impl Regions {
        pub fn build(c: &Collector) -> Self {
            let mut r = Regions::default();
            for (name, members) in &c.boundary_rels {
                let mut parts = [Vec::new(), Vec::new()];
                for (w, outer) in members {
                    if let Some(refs) = c.boundary_ways.get(w) {
                        parts[*outer as usize].push(refs.clone());
                    }
                }
                let conv = |ring: Vec<i64>| -> Option<Vec<(f64, f64)>> {
                    let pts: Option<Vec<(f64, f64)>> = ring
                        .iter()
                        .map(|n| c.boundary_coords.get(n).map(|p| (p.lon, p.lat)))
                        .collect();
                    pts.map(|p| simplify(&p, 0.0003))
                };
                let [inner, outer] = parts;
                let outer: Vec<_> = rings(outer).into_iter().filter_map(conv).collect();
                let inner: Vec<_> = rings(inner).into_iter().filter_map(conv).collect();
                if outer.is_empty() {
                    continue;
                }
                let mut bb = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                for p in outer.iter().flatten() {
                    bb = (bb.0.min(p.0), bb.1.min(p.1), bb.2.max(p.0), bb.3.max(p.1));
                }
                // клітинки, через які проходить межа: там точна перевірка для кожної точки
                for ring in outer.iter().chain(inner.iter()) {
                    for w in ring.windows(2) {
                        let (a, b) = (cell(w[0].0, w[0].1), cell(w[1].0, w[1].1));
                        for x in a.0.min(b.0)..=a.0.max(b.0) {
                            for y in a.1.min(b.1)..=a.1.max(b.1) {
                                r.border.insert((x, y));
                            }
                        }
                    }
                }
                r.list.push(Region {
                    name: name.clone(),
                    outer,
                    inner,
                    bbox: bb,
                });
            }
            r
        }

        pub fn names(&self) -> Vec<String> {
            self.list.iter().map(|r| r.name.clone()).collect()
        }

        fn exact(&self, p: (f64, f64)) -> Option<usize> {
            self.list.iter().position(|r| {
                p.0 >= r.bbox.0
                    && p.0 <= r.bbox.2
                    && p.1 >= r.bbox.1
                    && p.1 <= r.bbox.3
                    && r.outer.iter().any(|o| point_in_ring(p, o))
                    && !r.inner.iter().any(|i| point_in_ring(p, i))
            })
        }

        /// Назва області для точки.
        pub fn at(&self, p: &LatLon) -> Option<&str> {
            if self.list.is_empty() {
                return None;
            }
            let q = (p.lon, p.lat);
            let k = cell(q.0, q.1);
            let i = if self.border.contains(&k) {
                self.exact(q)
            } else {
                *self.cache.borrow_mut().entry(k).or_insert_with(|| {
                    self.exact(((k.0 as f64 + 0.5) * CELL, (k.1 as f64 + 0.5) * CELL))
                })
            };
            i.map(|i| self.list[i].name.as_str())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roads::RoadNetwork;

    /// Невелика ВИГАДАНА мережа у форматі OSM XML (не копія реальних даних OSM):
    /// траса з мостом і обмеженням маси, дорога під залізничним мостом без висоти,
    /// перетин з ЛЕП, переїзд, обмежувач висоти, одностороння вулиця, ґрунтовка,
    /// заборона для вантажівок і відірваний шматок дороги.
    pub const FIXTURE: &str = include_str!("../tests/fixtures/mini.osm");

    fn opts() -> ImportOptions {
        ImportOptions::new(BBox {
            south: 50.0,
            west: 30.0,
            north: 50.2,
            east: 30.2,
        })
    }

    #[test]
    fn imports_attributes() {
        let r = import_xml_str(FIXTURE, &opts()).unwrap();
        let by_way = |id: i64| r.roads.iter().filter(move |s| s.way_id == id);
        // траса розрізана на перехрестях
        assert!(by_way(100).count() >= 2);
        let bridge = by_way(101).next().unwrap();
        assert!(bridge.bridge);
        assert_eq!(bridge.max_weight_t, Some(40.0));
        // дорога під залізничним мостом без висоти — позначена
        assert!(by_way(102).any(|s| s.under_structure && s.max_height_m.is_none()));
        // перетин з ЛЕП
        assert!(by_way(103).any(|s| s.power_line_crossing));
        // переїзд і обмежувач висоти на точках
        assert!(by_way(103).any(|s| s.rail_crossing));
        assert!(by_way(104).any(|s| s.max_height_m == Some(3.8)));
        // одностороння в зворотному напрямку: геометрія розвернута
        let ow = by_way(105).next().unwrap();
        assert!(ow.oneway);
        assert!(ow.geometry[0].lon > ow.geometry.last().unwrap().lon);
        assert!(by_way(106).next().unwrap().hgv_forbidden);
        assert_eq!(by_way(107).next().unwrap().surface.as_deref(), Some("dirt"));
        // доріжка не дорога; відірваний шматок відкинуто
        assert_eq!(by_way(108).count(), 0);
        assert_eq!(by_way(109).count(), 0);
        assert!(r.stats.segments_dropped_small_components >= 1);
        assert!(r.landmarks.iter().any(|l| l.kind == "опора ЛЕП"));
        // області з меж OSM (точки межі лежать і поза ділянкою)
        assert_eq!(r.stats.regions.len(), 2);
        assert_eq!(
            by_way(102).next().unwrap().region.as_deref(),
            Some("Тестова область (вигадана)")
        );
        assert_eq!(
            by_way(104).next().unwrap().region.as_deref(),
            Some("Інша область (вигадана)")
        );
        assert!(r.stats.length_km > 1.0);
    }

    #[test]
    fn bbox_cuts_and_graph_builds() {
        let mut o = opts();
        o.bbox.east = 30.06; // половина траси за межею
        let r = import_xml_str(FIXTURE, &o).unwrap();
        assert!(r
            .roads
            .iter()
            .all(|s| s.geometry.iter().all(|p| o.bbox.contains(p))));
        // GeoJSON читається тим самим кодом, що й решта карт
        let full = import_xml_str(FIXTURE, &opts()).unwrap();
        let text = serde_json::to_string(&full.roads_geojson()).unwrap();
        let (f, skipped) = crate::geojson::parse(&text).unwrap();
        assert_eq!(skipped, 0);
        let net = RoadNetwork::from_features(&f);
        assert!(net.edges.iter().any(|e| e.attrs.under_structure));
        assert!(net.edges.iter().any(|e| e.attrs.power_line_crossing));
        assert!(net.edges.iter().any(|e| e.attrs.hgv_forbidden));
        assert!(net.edges.iter().all(|e| e.attrs.source == "OpenStreetMap"));
    }

    #[test]
    fn imports_terrain_obstacles() {
        let text = include_str!("../tests/fixtures/terrain.osm");
        let mut o = ImportOptions::new(BBox {
            south: 50.0,
            west: 30.0,
            north: 50.1,
            east: 30.1,
        });
        o.admin_level = None;
        let r = import_xml_str(text, &o).unwrap();
        let kinds: Vec<&str> = r.terrain.iter().map(|t| t.kind.as_str()).collect();
        assert!(kinds.contains(&"рів / канава"), "{kinds:?}");
        assert!(kinds.contains(&"насип"));
        assert!(kinds.contains(&"окоп / траншея"));
        assert!(kinds.contains(&"огорожа / стіна"));
        assert!(kinds.contains(&"річка / струмок"));
        // насип під самою дорогою — не перешкода поза дорогою
        assert!(r.terrain.iter().all(|t| t.way_id != 1));
        let wet = r.terrain.iter().find(|t| t.way_id == 12).unwrap();
        assert!(wet.area && wet.parts[0].len() == 5);
        // окоп частково поза ділянкою: лишився шматок у ній
        let tr = r.terrain.iter().find(|t| t.way_id == 13).unwrap();
        assert_eq!(tr.parts.len(), 1);
        assert_eq!(tr.parts[0].len(), 2);
        assert_eq!(r.stats.terrain_features, 6);
        let gj = serde_json::to_string(&r.terrain_geojson()).unwrap();
        let (f, skipped) = crate::geojson::parse(&gj).unwrap();
        assert_eq!((f.len(), skipped), (6, 0));
        o.terrain = false;
        assert!(import_xml_str(text, &o).unwrap().terrain.is_empty());
    }

    #[test]
    fn pbf_matches_xml() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mini.osm.pbf");
        let a = import_file(&path, &opts()).unwrap();
        let b = import_xml_str(FIXTURE, &opts()).unwrap();
        assert_eq!(a.roads.len(), b.roads.len());
        assert_eq!(a.landmarks.len(), b.landmarks.len());
        assert_eq!(a.stats.under_structures, b.stats.under_structures);
        assert_eq!(a.stats.wire_crossings, b.stats.wire_crossings);
        assert_eq!(a.stats.regions, b.stats.regions);
    }
}
