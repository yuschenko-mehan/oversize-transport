//! Перешкоди над шляхом на всіх видах транспорту: ЛЕП, контактна мережа, кабелі зв'язку,
//! протидронові (РЕБ) сітки, гілки дерев над дорогою, мости.
//!
//! Висота в карті часто невідома. Невідома висота — це не «безпечно»: таке місце позначається
//! для заміру лідаром перед проїздом, а за недостатньої висоти — окремий крок погодження з власником
//! (підняти чи відключити дроти, підняти сітку, обрізати гілки).

use crate::geojson::{Feature, Geometry};
use ot_core::LatLon;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverheadKind {
    /// ЛЕП (повітряна лінія електропередачі).
    PowerLine,
    /// Контактна мережа залізниці, трамвая чи тролейбуса.
    ContactLine,
    /// Повітряний кабель зв'язку чи освітлення.
    Cable,
    /// Протидронова (РЕБ) сітка над дорогою.
    AntiDroneNet,
    /// Гілки дерев, що наросли над дорогою.
    TreeCanopy,
    /// Міст, шляхопровід, трубопровід над шляхом.
    Bridge,
    Other,
}

impl OverheadKind {
    pub fn label_uk(&self) -> &'static str {
        match self {
            OverheadKind::PowerLine => "ЛЕП",
            OverheadKind::ContactLine => "контактна мережа",
            OverheadKind::Cable => "повітряний кабель",
            OverheadKind::AntiDroneNet => "протидронова сітка",
            OverheadKind::TreeCanopy => "гілки дерев над шляхом",
            OverheadKind::Bridge => "міст / шляхопровід",
            OverheadKind::Other => "перешкода над шляхом",
        }
    }

    /// Дроти, які власник може тимчасово підняти чи відключити.
    pub fn is_wire(&self) -> bool {
        matches!(
            self,
            OverheadKind::PowerLine | OverheadKind::ContactLine | OverheadKind::Cable
        )
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "power_line" | "power" | "line" | "minor_line" | "леп" => OverheadKind::PowerLine,
            "contact_line" | "catenary" | "trolley_wire" | "контактна мережа" => {
                OverheadKind::ContactLine
            }
            "cable" | "telecom" | "cable_overhead" | "кабель" => OverheadKind::Cable,
            "anti_drone_net" | "net" | "reb_net" | "сітка" | "реб-сітка" => {
                OverheadKind::AntiDroneNet
            }
            "tree_canopy" | "trees" | "branches" | "дерева" | "гілки" => {
                OverheadKind::TreeCanopy
            }
            "bridge" | "міст" => OverheadKind::Bridge,
            _ => OverheadKind::Other,
        }
    }
}

/// Одна перешкода над шляхом у конкретному місці.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverheadItem {
    pub kind: OverheadKind,
    pub at: LatLon,
    /// Висота найнижчої точки над поверхнею (дороги / головки рейки / розрахункового рівня води), м.
    #[serde(default)]
    pub height_m: Option<f64>,
    /// Напруга ЛЕП, кВ (з карти, якщо вказана).
    #[serde(default)]
    pub voltage_kv: Option<f64>,
    #[serde(default)]
    pub name: Option<String>,
    /// Звідки висота: "OpenStreetMap", "лідар 2026-12-20", "власник лінії" тощо.
    #[serde(default)]
    pub source: Option<String>,
}

impl OverheadItem {
    /// Масив `overhead` у властивостях лінії GeoJSON:
    /// `[{"kind":"power_line","lat":50.1,"lon":30.2,"height_m":7.5,"voltage_kv":110}]`.
    pub fn list_from_feature(f: &Feature) -> Vec<OverheadItem> {
        let Some(Value::Array(a)) = f.properties.get("overhead") else {
            return Vec::new();
        };
        a.iter()
            .filter_map(|v| {
                let o = v.as_object()?;
                let num = |k: &str| match o.get(k)? {
                    Value::Number(n) => n.as_f64(),
                    Value::String(s) => crate::geojson::parse_measure(s),
                    _ => None,
                };
                Some(OverheadItem {
                    kind: OverheadKind::parse(o.get("kind")?.as_str()?),
                    at: LatLon::new(num("lat")?, num("lon")?),
                    height_m: num("height_m"),
                    voltage_kv: num("voltage_kv"),
                    name: o.get("name").and_then(|v| v.as_str()).map(String::from),
                    source: o.get("source").and_then(|v| v.as_str()).map(String::from),
                })
            })
            .collect()
    }

    pub fn to_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        m.insert(
            "kind".into(),
            serde_json::to_value(self.kind).unwrap_or(Value::Null),
        );
        // координати з точністю ~1 см без довгих хвостів
        m.insert("lat".into(), Value::from((self.at.lat * 1e7).round() / 1e7));
        m.insert("lon".into(), Value::from((self.at.lon * 1e7).round() / 1e7));
        if let Some(h) = self.height_m {
            m.insert("height_m".into(), h.into());
        }
        if let Some(v) = self.voltage_kv {
            m.insert("voltage_kv".into(), v.into());
        }
        if let Some(n) = &self.name {
            m.insert("name".into(), n.clone().into());
        }
        if let Some(s) = &self.source {
            m.insert("source".into(), s.clone().into());
        }
        Value::Object(m)
    }
}

/// Перешкода, нанесена окремо від карти (замір лідаром, обхід, позначка водія): точка або лінія.
#[derive(Clone, Debug)]
pub struct OverheadObstacle {
    pub item: OverheadItem,
    /// Лінія перешкоди (наприклад, ЛЕП) або одна точка.
    pub line: Vec<LatLon>,
}

/// Читає перешкоди з GeoJSON (точки або лінії) з властивостями `kind`, `height_m`, `voltage_kv`, `name`, `source`.
pub fn obstacles_from_features(features: &[Feature]) -> Vec<OverheadObstacle> {
    let mut out = Vec::new();
    for f in features {
        let kind = OverheadKind::parse(&f.str_prop(&["kind", "type"]).unwrap_or_default());
        let lines: Vec<Vec<LatLon>> = match &f.geometry {
            Geometry::Point(p) => vec![vec![*p]],
            Geometry::LineString(l) => vec![l.clone()],
            Geometry::MultiLineString(ls) => ls.clone(),
            _ => continue,
        };
        for line in lines {
            if line.is_empty() {
                continue;
            }
            out.push(OverheadObstacle {
                item: OverheadItem {
                    kind,
                    at: line[line.len() / 2],
                    height_m: f.num_prop(&["height_m", "clearance_m", "height"]),
                    voltage_kv: f.num_prop(&["voltage_kv"]),
                    name: f.str_prop(&["name"]),
                    source: f.str_prop(&["source"]),
                },
                line,
            });
        }
    }
    out
}

/// Наносить перешкоди (замір лідаром, позначки) на лінії графа: лінія перешкоди (ЛЕП, кабель) — на шматки,
/// які вона перетинає; точка — на шматки, ближчі за `point_radius_m`. Повертає, скільки шматків отримали перешкоду.
pub fn add_obstacles_to<'a>(
    targets: impl Iterator<Item = (&'a Vec<LatLon>, &'a mut Vec<OverheadItem>)>,
    obstacles: &[OverheadObstacle],
    point_radius_m: f64,
) -> usize {
    use ot_core::geo::segments_intersect;
    let mut n = 0;
    for (geom, list) in targets {
        if geom.is_empty() {
            continue;
        }
        let frame = ot_core::LocalFrame::new(geom[0]);
        let xy = |p: &LatLon| frame.to_xy(p);
        let mut hit = false;
        for ob in obstacles {
            let at = if ob.line.len() >= 2 {
                let mut found = None;
                'outer: for g in geom.windows(2) {
                    for l in ob.line.windows(2) {
                        if segments_intersect(xy(&g[0]), xy(&g[1]), xy(&l[0]), xy(&l[1])) {
                            found = Some(LatLon::new(
                                (g[0].lat + g[1].lat + l[0].lat + l[1].lat) / 4.0,
                                (g[0].lon + g[1].lon + l[0].lon + l[1].lon) / 4.0,
                            ));
                            break 'outer;
                        }
                    }
                }
                found
            } else if crate::graph::distance_to_polyline_m(&ob.line[0], geom) <= point_radius_m {
                Some(ob.line[0])
            } else {
                None
            };
            if let Some(at) = at {
                if !list
                    .iter()
                    .any(|o| o.kind == ob.item.kind && o.at.haversine_m(&at) < 5.0)
                {
                    list.push(OverheadItem {
                        at,
                        ..ob.item.clone()
                    });
                    hit = true;
                }
            }
        }
        n += hit as usize;
    }
    n
}

/// Напруга з тегу OSM `voltage` (вольти, кілька значень через «;») → найбільша, кВ.
pub fn osm_voltage_kv(v: &str) -> Option<f64> {
    v.split(';')
        .filter_map(|p| p.trim().parse::<f64>().ok())
        .filter(|x| *x > 0.0)
        .reduce(f64::max)
        .map(|x| x / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_overhead_list_and_obstacles() {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"x","overhead":[{"kind":"power_line","lat":50.1,"lon":30.2,"voltage_kv":330},{"kind":"net","lat":50.2,"lon":30.3,"height_m":"4.6 m"}]},"geometry":{"type":"LineString","coordinates":[[30.2,50.1],[30.3,50.2]]}},
          {"type":"Feature","properties":{"kind":"tree_canopy","height_m":4.4,"source":"лідар"},"geometry":{"type":"Point","coordinates":[30.25,50.15]}}
        ]}"#;
        let (f, _) = crate::geojson::parse(t).unwrap();
        let l = OverheadItem::list_from_feature(&f[0]);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].kind, OverheadKind::PowerLine);
        assert_eq!(l[0].height_m, None);
        assert_eq!(l[1].kind, OverheadKind::AntiDroneNet);
        assert_eq!(l[1].height_m, Some(4.6));
        let back = OverheadItem::list_from_feature(&Feature {
            id: None,
            geometry: f[0].geometry.clone(),
            properties: serde_json::json!({"overhead":[l[0].to_json()]})
                .as_object()
                .unwrap()
                .clone(),
        });
        assert_eq!(back[0], l[0]);
        let obs = obstacles_from_features(&f[1..]);
        assert_eq!(obs[0].item.kind, OverheadKind::TreeCanopy);
        assert!(OverheadKind::PowerLine.is_wire() && !OverheadKind::AntiDroneNet.is_wire());
        assert_eq!(osm_voltage_kv("110000;10000"), Some(110.0));
    }

    #[test]
    fn obstacles_land_on_crossed_rail() {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"railway":"rail","name":"A"},"geometry":{"type":"LineString","coordinates":[[30.4,50.5],[30.5,50.5],[30.6,50.5]]}},
          {"type":"Feature","properties":{"kind":"power_line","height_m":6.1,"source":"лідар"},"geometry":{"type":"LineString","coordinates":[[30.45,50.49],[30.45,50.51]]}},
          {"type":"Feature","properties":{"kind":"cable"},"geometry":{"type":"Point","coordinates":[30.55,50.5001]}}
        ]}"#;
        let (f, _) = crate::geojson::parse(t).unwrap();
        let mut g = crate::rail::RailNetwork::from_features(&f[..1]);
        let obs = obstacles_from_features(&f[1..]);
        // одна ділянка в обох напрямках, на ній і ЛЕП, і кабель
        assert_eq!(g.add_obstacles(&obs, 20.0), 2);
        let e = &g.edges[0];
        assert_eq!(e.attrs.overhead.len(), 2);
        assert_eq!(e.attrs.overhead[0].height_m, Some(6.1));
        assert!((e.attrs.overhead[0].at.lon - 30.45).abs() < 1e-6);
        // повторне нанесення не дублює
        assert_eq!(g.add_obstacles(&obs, 20.0), 0);
    }
}
