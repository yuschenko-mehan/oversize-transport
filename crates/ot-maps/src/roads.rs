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
        let (n, d) = net.nearest_node(&LatLon::new(50.5001, 30.5)).unwrap();
        assert!(d < 20.0);
        assert_eq!(net.nodes[n], LatLon::new(50.5, 30.5));
    }
}
