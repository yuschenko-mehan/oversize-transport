//! Дорожній граф з обмеженнями для великогабаритних перевезень.

use crate::geojson::{Feature, Geometry};
use ot_core::geo::polyline_length_m;
use ot_core::{LatLon, Result};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Default, Serialize)]
pub struct RoadAttrs {
    pub name: String,
    pub max_height_m: Option<f64>,
    pub max_width_m: Option<f64>,
    pub max_weight_t: Option<f64>,
    pub max_axle_t: Option<f64>,
    pub bridge: bool,
    pub tunnel: bool,
    pub rail_crossing: bool,
    /// Висота дротів ЛЕП/контактної мережі над дорогою, якщо перетинає.
    pub power_line_height_m: Option<f64>,
    /// Дорога перетинає ЛЕП чи контактну мережу (висота дротів може бути невідома).
    pub power_line_crossing: bool,
    /// Дорога проходить під мостом чи шляхопроводом, висота якого в карті не вказана.
    pub under_structure: bool,
    /// Рух вантажівок заборонено (знак, `hgv=no`, приватна дорога).
    pub hgv_forbidden: bool,
    /// Що нависає над дорогою: антидронова сітка, крони дерев (висота в `max_height_m`, якщо виміряна).
    pub overhead: Option<String>,
    pub paved: bool,
    pub oneway: bool,
    pub urban: bool,
    pub region: Option<String>,
    pub class: String,
    /// Звідки дані (для звітів): "osm", "survey", "demo" тощо.
    pub source: String,
}

impl RoadAttrs {
    /// Розбір властивостей: свої ключі або ключі OpenStreetMap.
    pub fn from_feature(f: &Feature) -> Self {
        let class = f
            .str_prop(&["class", "highway"])
            .unwrap_or_else(|| "road".into());
        let surface = f
            .str_prop(&["surface"])
            .unwrap_or_default()
            .to_ascii_lowercase();
        let unpaved = matches!(
            surface.as_str(),
            "unpaved"
                | "dirt"
                | "ground"
                | "gravel"
                | "sand"
                | "grass"
                | "earth"
                | "mud"
                | "compacted"
                | "fine_gravel"
        ) || matches!(class.as_str(), "track" | "path");
        Self {
            name: f
                .str_prop(&["name:uk", "name", "ref"])
                .unwrap_or_else(|| "без назви".into()),
            max_height_m: f.num_prop(&["max_height_m", "maxheight", "maxheight:physical"]),
            max_width_m: f.num_prop(&["max_width_m", "maxwidth", "maxwidth:physical"]),
            max_weight_t: f.num_prop(&["max_weight_t", "maxweight"]),
            max_axle_t: f.num_prop(&["max_axle_t", "maxaxleload"]),
            bridge: f.bool_prop(&["bridge"]),
            tunnel: f.bool_prop(&["tunnel"]),
            rail_crossing: f.bool_prop(&["rail_crossing"])
                || f.str_prop(&["railway"]).as_deref() == Some("level_crossing"),
            power_line_height_m: f.num_prop(&["power_line_height_m"]),
            power_line_crossing: f.bool_prop(&["power_line_crossing"]),
            under_structure: f.bool_prop(&["under_structure"]),
            hgv_forbidden: f.bool_prop(&["hgv_forbidden"])
                || f.str_prop(&["hgv"]).as_deref() == Some("no"),
            overhead: f.str_prop(&["overhead"]),
            paved: !unpaved,
            oneway: f.bool_prop(&["oneway"]),
            urban: f.bool_prop(&["urban"])
                || matches!(class.as_str(), "residential" | "living_street"),
            region: f.str_prop(&["region", "oblast"]),
            class,
            source: f.str_prop(&["source"]).unwrap_or_else(|| "невідомо".into()),
        }
    }
}

/// Точка посередині ламаної (за довжиною).
fn halfway(g: &[(f64, f64)]) -> (f64, f64) {
    let len: f64 = g
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum();
    let mut left = len / 2.0;
    for w in g.windows(2) {
        let d = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        if d >= left && d > 0.0 {
            let t = left / d;
            return (
                w[0].0 + t * (w[1].0 - w[0].0),
                w[0].1 + t * (w[1].1 - w[0].1),
            );
        }
        left -= d;
    }
    g[g.len() - 1]
}

/// Назва нависання для звітів за словом з позначки.
pub fn overhead_kind(k: Option<&str>) -> String {
    let k = k.unwrap_or("").trim();
    let l = k.to_lowercase();
    if l.is_empty()
        || l.contains("net")
        || l.contains("сітк")
        || l.contains("рэб")
        || l.contains("реб")
    {
        crate::osm::OVERHEAD_NET.to_string()
    } else if l.contains("tree")
        || l.contains("canopy")
        || l.contains("крон")
        || l.contains("дерев")
        || l.contains("гілк")
    {
        CANOPY.to_string()
    } else {
        k.to_string()
    }
}

/// Назва «дерева над дорогою» у звітах.
pub const CANOPY: &str = "крони дерев над дорогою";

#[derive(Clone, Debug, Serialize)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub geometry: Vec<LatLon>,
    pub length_m: f64,
    pub attrs: RoadAttrs,
}

#[derive(Clone, Debug, Default)]
pub struct RoadNetwork {
    pub nodes: Vec<LatLon>,
    pub edges: Vec<Edge>,
    /// Вихідні ребра для кожного вузла (індекси в `edges`).
    pub out: Vec<Vec<usize>>,
}

fn key(p: &LatLon) -> (i64, i64) {
    ((p.lat * 1e6).round() as i64, (p.lon * 1e6).round() as i64)
}

impl RoadNetwork {
    /// Будує граф з ліній GeoJSON. Лінії розрізаються у спільних вершинах (перехрестях),
    /// як це прийнято в даних OpenStreetMap.
    pub fn from_features(features: &[Feature]) -> Self {
        let mut lines: Vec<(Vec<LatLon>, RoadAttrs)> = Vec::new();
        for f in features {
            let attrs = RoadAttrs::from_feature(f);
            match &f.geometry {
                Geometry::LineString(l) if l.len() >= 2 => lines.push((l.clone(), attrs)),
                Geometry::MultiLineString(ls) => {
                    for l in ls.iter().filter(|l| l.len() >= 2) {
                        lines.push((l.clone(), attrs.clone()));
                    }
                }
                _ => {}
            }
        }
        let mut count: HashMap<(i64, i64), usize> = HashMap::new();
        for (l, _) in &lines {
            for (i, p) in l.iter().enumerate() {
                let w = if i == 0 || i == l.len() - 1 { 2 } else { 1 };
                *count.entry(key(p)).or_default() += w;
            }
        }
        let mut net = RoadNetwork::default();
        let mut ids: HashMap<(i64, i64), usize> = HashMap::new();
        let mut node = |net: &mut RoadNetwork, p: &LatLon| -> usize {
            *ids.entry(key(p)).or_insert_with(|| {
                net.nodes.push(*p);
                net.out.push(Vec::new());
                net.nodes.len() - 1
            })
        };
        for (l, attrs) in lines {
            let mut start = 0;
            for i in 1..l.len() {
                let is_node = i == l.len() - 1 || count.get(&key(&l[i])).copied().unwrap_or(0) >= 2;
                if !is_node {
                    continue;
                }
                let geom = l[start..=i].to_vec();
                let a = node(&mut net, &geom[0]);
                let b = node(&mut net, &geom[geom.len() - 1]);
                if a != b {
                    net.add_edge(a, b, geom.clone(), attrs.clone());
                    if !attrs.oneway {
                        let mut rev = geom;
                        rev.reverse();
                        net.add_edge(b, a, rev, attrs.clone());
                    }
                }
                start = i;
            }
        }
        net
    }

    fn add_edge(&mut self, from: usize, to: usize, geometry: Vec<LatLon>, attrs: RoadAttrs) {
        let length_m = polyline_length_m(&geometry);
        self.edges.push(Edge {
            from,
            to,
            geometry,
            length_m,
            attrs,
        });
        self.out[from].push(self.edges.len() - 1);
    }

    pub fn load_geojson(path: &std::path::Path) -> Result<Self> {
        let (f, _) = crate::geojson::load(path)?;
        Ok(Self::from_features(&f))
    }

    /// Позначки над дорогою, зроблені людьми: антидронові сітки, крони дерев, тимчасові перекриття.
    /// Точка або лінія GeoJSON з властивостями `kind` (`net`/`сітка`, `trees`/`крони` або свій текст),
    /// необов'язково `height_m` — виміряна висота проїзду, `date`, `note`. Позначка діє на ділянки дороги
    /// в межах `tolerance_m`. Повертає, скільки ребер графа позначено.
    pub fn apply_overhead_marks(&mut self, marks: &[Feature], tolerance_m: f64) -> usize {
        use ot_core::geo::point_segment_distance;
        let Some(origin) = self.nodes.first().copied() else {
            return 0;
        };
        let frame = ot_core::LocalFrame::new(origin);
        let mut touched = std::collections::HashSet::new();
        for m in marks {
            let kind = overhead_kind(m.str_prop(&["kind", "type"]).as_deref());
            let height = m.num_prop(&["height_m", "clearance_m", "maxheight"]);
            let date = m.str_prop(&["date"]);
            let label = match &date {
                Some(d) => format!("{kind} (позначка від {d})"),
                None => format!("{kind} (позначка)"),
            };
            let lines: Vec<Vec<(f64, f64)>> = match &m.geometry {
                Geometry::Point(p) => vec![vec![frame.to_xy(p), frame.to_xy(p)]],
                Geometry::LineString(l) => vec![l.iter().map(|p| frame.to_xy(p)).collect()],
                Geometry::MultiLineString(ls) => ls
                    .iter()
                    .map(|l| l.iter().map(|p| frame.to_xy(p)).collect())
                    .collect(),
                _ => continue,
            };
            let is_point = matches!(m.geometry, Geometry::Point(_));
            for (ei, e) in self.edges.iter_mut().enumerate() {
                let g: Vec<(f64, f64)> = e.geometry.iter().map(|p| frame.to_xy(p)).collect();
                let near = |q: (f64, f64), line: &[(f64, f64)]| {
                    line.windows(2)
                        .map(|w| point_segment_distance(q, w[0], w[1]))
                        .fold(f64::INFINITY, f64::min)
                        <= tolerance_m
                };
                let hit = lines.iter().any(|l| {
                    if is_point {
                        near(l[0], &g)
                    } else {
                        // лінія позначки йде вздовж дороги: середина ребра біля неї
                        near(halfway(&g), l)
                    }
                });
                if !hit {
                    continue;
                }
                e.attrs.overhead = Some(label.clone());
                if let Some(h) = height {
                    e.attrs.max_height_m = Some(e.attrs.max_height_m.map_or(h, |x| x.min(h)));
                }
                touched.insert(ei);
            }
        }
        touched.len()
    }

    /// Найближчий вузол і відстань до нього.
    pub fn nearest_node(&self, p: &LatLon) -> Option<(usize, f64)> {
        self.nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (i, n.haversine_m(p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geojson::parse;

    #[test]
    fn splits_at_intersections() {
        // Хрест: дві лінії, що перетинаються в спільній вершині (30.5, 50.5)
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"A","maxheight":"4.5"},"geometry":{"type":"LineString","coordinates":[[30.4,50.5],[30.5,50.5],[30.6,50.5]]}},
          {"type":"Feature","properties":{"name":"B","oneway":"yes","surface":"dirt"},"geometry":{"type":"LineString","coordinates":[[30.5,50.4],[30.5,50.5],[30.5,50.6]]}}
        ]}"#;
        let (f, _) = parse(t).unwrap();
        let net = RoadNetwork::from_features(&f);
        assert_eq!(net.nodes.len(), 5);
        // A: 2 сегменти × 2 напрямки; B: 2 сегменти × 1 напрямок
        assert_eq!(net.edges.len(), 6);
        let b = net.edges.iter().find(|e| e.attrs.name == "B").unwrap();
        assert!(!b.attrs.paved && b.attrs.oneway);
        let a = net.edges.iter().find(|e| e.attrs.name == "A").unwrap();
        assert_eq!(a.attrs.max_height_m, Some(4.5));
        // позначка: сітка над дорогою A з виміряною висотою, крони над B без висоти
        let marks = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"kind":"сітка РЕБ","height_m":4.1,"date":"2026-12-20"},"geometry":{"type":"LineString","coordinates":[[30.42,50.5],[30.48,50.5]]}},
          {"type":"Feature","properties":{"kind":"trees"},"geometry":{"type":"Point","coordinates":[30.5,50.45]}}
        ]}"#;
        let mut net2 = net.clone();
        let n = net2.apply_overhead_marks(&parse(marks).unwrap().0, 15.0);
        assert_eq!(n, 3, "A в обидва боки + B вниз");
        let a2 = net2
            .edges
            .iter()
            .find(|e| e.attrs.name == "A" && e.geometry[0].lon < 30.45)
            .unwrap();
        assert_eq!(a2.attrs.max_height_m, Some(4.1));
        assert!(a2.attrs.overhead.as_deref().unwrap().contains("сітка"));
        let b2 = net2
            .edges
            .iter()
            .find(|e| e.attrs.name == "B" && e.geometry[0].lat < 50.45)
            .unwrap();
        assert!(b2.attrs.overhead.as_deref().unwrap().starts_with(CANOPY));
        assert_eq!(b2.attrs.max_height_m, None);
        let (n, d) = net.nearest_node(&LatLon::new(50.5001, 30.5)).unwrap();
        assert!(d < 20.0);
        assert_eq!(net.nodes[n], LatLon::new(50.5, 30.5));
    }
}
