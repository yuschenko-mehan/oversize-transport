//! Загальний граф ліній (залізниця, водні шляхи): лінії розрізаються у спільних вершинах,
//! як у даних OpenStreetMap. Дорожній граф ([`crate::RoadNetwork`]) будується так само.

use crate::geojson::{Feature, Geometry};
use ot_core::geo::polyline_length_m;
use ot_core::{LatLon, LocalFrame};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize)]
pub struct GraphEdge<A> {
    pub from: usize,
    pub to: usize,
    pub geometry: Vec<LatLon>,
    pub length_m: f64,
    pub attrs: A,
}

#[derive(Clone, Debug)]
pub struct Graph<A> {
    pub nodes: Vec<LatLon>,
    pub edges: Vec<GraphEdge<A>>,
    /// Вихідні ребра для кожного вузла (індекси в `edges`).
    pub out: Vec<Vec<usize>>,
}

impl<A> Default for Graph<A> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            out: Vec::new(),
        }
    }
}

fn key(p: &LatLon) -> (i64, i64) {
    ((p.lat * 1e6).round() as i64, (p.lon * 1e6).round() as i64)
}

/// Атрибути, які можна прочитати з об'єкта GeoJSON.
pub trait LineAttrs: Clone {
    fn from_feature(f: &Feature) -> Self;
    /// Рух лише в напрямку лінії.
    fn oneway(&self) -> bool {
        false
    }
    /// Залишити в атрибутах шматка лінії лише те, що стосується саме цієї геометрії
    /// (наприклад, перетини з ЛЕП поруч із цим шматком).
    fn restrict_to(&mut self, _geometry: &[LatLon]) {}
}

impl<A: LineAttrs> Graph<A> {
    pub fn from_features(features: &[Feature]) -> Self {
        let mut lines = Vec::new();
        for f in features {
            let attrs = A::from_feature(f);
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
        Self::from_lines(lines)
    }

    pub fn load_geojson(path: &std::path::Path) -> ot_core::Result<Self> {
        let (f, _) = crate::geojson::load(path)?;
        Ok(Self::from_features(&f))
    }

    /// Будує граф з ліній; лінії розрізаються там, де вершина спільна для кількох ліній.
    pub fn from_lines(lines: Vec<(Vec<LatLon>, A)>) -> Self {
        let mut count: HashMap<(i64, i64), usize> = HashMap::new();
        for (l, _) in &lines {
            for (i, p) in l.iter().enumerate() {
                let w = if i == 0 || i == l.len() - 1 { 2 } else { 1 };
                *count.entry(key(p)).or_default() += w;
            }
        }
        let mut g = Graph::default();
        let mut ids: HashMap<(i64, i64), usize> = HashMap::new();
        for (l, attrs) in lines {
            let mut start = 0;
            for i in 1..l.len() {
                let is_node = i == l.len() - 1 || count.get(&key(&l[i])).copied().unwrap_or(0) >= 2;
                if !is_node {
                    continue;
                }
                let geom = l[start..=i].to_vec();
                let a = g.node(&mut ids, &geom[0]);
                let b = g.node(&mut ids, &geom[geom.len() - 1]);
                if a != b {
                    let mut at = attrs.clone();
                    at.restrict_to(&geom);
                    let oneway = at.oneway();
                    g.add_edge(a, b, geom.clone(), at.clone());
                    if !oneway {
                        let mut rev = geom;
                        rev.reverse();
                        g.add_edge(b, a, rev, at);
                    }
                }
                start = i;
            }
        }
        g
    }
}

impl<A> Graph<A> {
    fn node(&mut self, ids: &mut HashMap<(i64, i64), usize>, p: &LatLon) -> usize {
        *ids.entry(key(p)).or_insert_with(|| {
            self.nodes.push(*p);
            self.out.push(Vec::new());
            self.nodes.len() - 1
        })
    }

    fn add_edge(&mut self, from: usize, to: usize, geometry: Vec<LatLon>, attrs: A) {
        let length_m = polyline_length_m(&geometry);
        self.edges.push(GraphEdge {
            from,
            to,
            geometry,
            length_m,
            attrs,
        });
        self.out[from].push(self.edges.len() - 1);
    }

    /// Найближчий вузол серед тих, для яких `ok` повертає true.
    pub fn nearest_node_where(
        &self,
        p: &LatLon,
        ok: impl Fn(usize) -> bool,
    ) -> Option<(usize, f64)> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| ok(*i))
            .map(|(i, n)| (i, n.haversine_m(p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    pub fn nearest_node(&self, p: &LatLon) -> Option<(usize, f64)> {
        self.nearest_node_where(p, |_| true)
    }
}

impl<A: HasOverhead> Graph<A> {
    /// Наносить перешкоди над шляхом (див. [`crate::overhead::add_obstacles_to`]).
    pub fn add_obstacles(
        &mut self,
        obstacles: &[crate::overhead::OverheadObstacle],
        point_radius_m: f64,
    ) -> usize {
        crate::overhead::add_obstacles_to(
            self.edges
                .iter_mut()
                .map(|e| (&e.geometry, e.attrs.overhead_mut())),
            obstacles,
            point_radius_m,
        )
    }
}

/// Атрибути з переліком перешкод над шляхом.
pub trait HasOverhead {
    fn overhead_mut(&mut self) -> &mut Vec<crate::overhead::OverheadItem>;
}

/// Відстань від точки до ламаної, м (локальна площина навколо точки).
pub fn distance_to_polyline_m(p: &LatLon, line: &[LatLon]) -> f64 {
    let frame = LocalFrame::new(*p);
    let pts: Vec<(f64, f64)> = line.iter().map(|q| frame.to_xy(q)).collect();
    match pts.len() {
        0 => f64::INFINITY,
        1 => pts[0].0.hypot(pts[0].1),
        _ => pts
            .windows(2)
            .map(|w| ot_core::geo::point_segment_distance((0.0, 0.0), w[0], w[1]))
            .fold(f64::INFINITY, f64::min),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug)]
    struct Name(String);
    impl LineAttrs for Name {
        fn from_feature(f: &Feature) -> Self {
            Name(f.str_prop(&["name"]).unwrap_or_default())
        }
    }

    #[test]
    fn splits_like_roads() {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"A"},"geometry":{"type":"LineString","coordinates":[[30.4,50.5],[30.5,50.5],[30.6,50.5]]}},
          {"type":"Feature","properties":{"name":"B"},"geometry":{"type":"LineString","coordinates":[[30.5,50.4],[30.5,50.5]]}}
        ]}"#;
        let (f, _) = crate::geojson::parse(t).unwrap();
        let g: Graph<Name> = Graph::from_features(&f);
        assert_eq!(g.nodes.len(), 4);
        assert_eq!(g.edges.len(), 6);
        assert!(g.edges.iter().any(|e| e.attrs.0 == "B"));
        let d = distance_to_polyline_m(&LatLon::new(50.501, 30.45), &g.edges[0].geometry);
        assert!((d - 111.0).abs() < 5.0, "{d}");
    }
}
