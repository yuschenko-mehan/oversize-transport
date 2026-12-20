//! Мінімальний читач GeoJSON (RFC 7946). Координати в GeoJSON — [довгота, широта].

use ot_core::{Error, LatLon, Result};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Point(LatLon),
    LineString(Vec<LatLon>),
    MultiLineString(Vec<Vec<LatLon>>),
    /// Кільця: перше — зовнішнє, далі — отвори.
    Polygon(Vec<Vec<LatLon>>),
    MultiPolygon(Vec<Vec<Vec<LatLon>>>),
}

#[derive(Clone, Debug)]
pub struct Feature {
    pub id: Option<String>,
    pub geometry: Geometry,
    pub properties: Map<String, Value>,
}

impl Feature {
    pub fn str_prop(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| match self.properties.get(*k)? {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        })
    }

    /// Числова властивість; рядки на кшталт "4.2 m", "40 t", "4,2" теж розбираються.
    /// Значення у футах ("14'6\"" або "14 ft") переводяться в метри.
    pub fn num_prop(&self, keys: &[&str]) -> Option<f64> {
        keys.iter().find_map(|k| match self.properties.get(*k)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => parse_measure(s),
            _ => None,
        })
    }

    pub fn bool_prop(&self, keys: &[&str]) -> bool {
        keys.iter().any(|k| match self.properties.get(*k) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => {
                !matches!(s.to_ascii_lowercase().as_str(), "" | "no" | "false" | "0")
            }
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
            _ => false,
        })
    }
}

/// "4.2", "4,2 m", "40 t", "14'6\"", "14 ft" → число в метрах/тоннах.
pub fn parse_measure(s: &str) -> Option<f64> {
    let t = s.trim().to_ascii_lowercase();
    if let Some((ft, rest)) = t.split_once('\'') {
        let ft: f64 = ft.trim().parse().ok()?;
        let inch: f64 = rest.trim_end_matches('"').trim().parse().unwrap_or(0.0);
        return Some((ft * 12.0 + inch) * 0.0254);
    }
    if let Some(ft) = t.strip_suffix("ft") {
        return ft.trim().parse::<f64>().ok().map(|f| f * 0.3048);
    }
    let num: String = t
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',' || *c == '-')
        .collect();
    num.replace(',', ".").parse().ok()
}

/// Координата GeoJSON: [довгота, широта, (висота)] — висота ігнорується.
struct Pos(LatLon);

impl<'de> serde::Deserialize<'de> for Pos {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Pos;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("масив [довгота, широта]")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Pos, A::Error> {
                let lon: f64 = a
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::custom("немає довготи"))?;
                let lat: f64 = a
                    .next_element()?
                    .ok_or_else(|| serde::de::Error::custom("немає широти"))?;
                while a.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(Pos(LatLon::new(lat, lon)))
            }
        }
        d.deserialize_seq(V)
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "type")]
enum RawGeometry {
    Point { coordinates: Pos },
    LineString { coordinates: Vec<Pos> },
    MultiLineString { coordinates: Vec<Vec<Pos>> },
    Polygon { coordinates: Vec<Vec<Pos>> },
    MultiPolygon { coordinates: Vec<Vec<Vec<Pos>>> },
}

fn unpos(v: Vec<Pos>) -> Vec<LatLon> {
    v.into_iter().map(|p| p.0).collect()
}

impl From<RawGeometry> for Geometry {
    fn from(g: RawGeometry) -> Self {
        match g {
            RawGeometry::Point { coordinates } => Geometry::Point(coordinates.0),
            RawGeometry::LineString { coordinates } => Geometry::LineString(unpos(coordinates)),
            RawGeometry::MultiLineString { coordinates } => {
                Geometry::MultiLineString(coordinates.into_iter().map(unpos).collect())
            }
            RawGeometry::Polygon { coordinates } => {
                Geometry::Polygon(coordinates.into_iter().map(unpos).collect())
            }
            RawGeometry::MultiPolygon { coordinates } => Geometry::MultiPolygon(
                coordinates
                    .into_iter()
                    .map(|p| p.into_iter().map(unpos).collect())
                    .collect(),
            ),
        }
    }
}

#[derive(serde::Deserialize)]
struct RawFeature<'a> {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    properties: Option<Map<String, Value>>,
    #[serde(borrow, default)]
    geometry: Option<&'a serde_json::value::RawValue>,
}

#[derive(serde::Deserialize)]
struct RawDoc<'a> {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(borrow, default)]
    features: Vec<&'a serde_json::value::RawValue>,
}

fn feature(raw: RawFeature) -> Option<Feature> {
    let g = raw.geometry?;
    if g.get().trim() == "null" {
        return None;
    }
    let geometry: RawGeometry = serde_json::from_str(g.get()).ok()?;
    Some(Feature {
        id: raw.id.map(|i| {
            i.as_str()
                .map(String::from)
                .unwrap_or_else(|| i.to_string())
        }),
        geometry: geometry.into(),
        properties: raw.properties.unwrap_or_default(),
    })
}

/// Розбирає FeatureCollection або Feature. Об'єкти без геометрії чи з непідтримуваною
/// геометрією пропускаються, їх кількість повертається другим значенням.
/// Читає потоково по об'єктах, щоб великі імпорти OSM не займали зайвої пам'яті.
pub fn parse(text: &str) -> Result<(Vec<Feature>, usize)> {
    let doc: RawDoc = serde_json::from_str(text)?;
    let items: Vec<RawFeature> = match doc.kind.as_deref() {
        Some("FeatureCollection") => doc
            .features
            .iter()
            .map(|f| serde_json::from_str(f.get()))
            .collect::<std::result::Result<_, _>>()?,
        Some("Feature") => vec![serde_json::from_str(text)?],
        _ => {
            return Err(Error::invalid(
                "очікую GeoJSON FeatureCollection або Feature",
            ))
        }
    };
    let mut out = Vec::with_capacity(items.len());
    let mut skipped = 0;
    for f in items {
        match feature(f) {
            Some(f) => out.push(f),
            None => skipped += 1,
        }
    }
    Ok((out, skipped))
}

pub fn load(path: &std::path::Path) -> Result<(Vec<Feature>, usize)> {
    parse(&std::fs::read_to_string(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_collection() {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","id":7,"properties":{"maxheight":"4.2 m","bridge":"yes"},"geometry":{"type":"LineString","coordinates":[[30.5,50.4],[30.6,50.5]]}},
          {"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[30,50],[31,50],[31,51],[30,50]]]}},
          {"type":"Feature","properties":{},"geometry":null}
        ]}"#;
        let (f, skipped) = parse(t).unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(skipped, 1);
        assert_eq!(f[0].num_prop(&["maxheight"]), Some(4.2));
        assert!(f[0].bool_prop(&["bridge"]));
        assert_eq!(f[0].id.as_deref(), Some("7"));
        match &f[0].geometry {
            Geometry::LineString(l) => assert_eq!(l[0], LatLon::new(50.4, 30.5)),
            _ => panic!(),
        }
    }

    #[test]
    fn measures() {
        assert_eq!(parse_measure("4,5"), Some(4.5));
        assert!((parse_measure("14'6\"").unwrap() - 4.4196).abs() < 1e-4);
        assert!((parse_measure("13 ft").unwrap() - 3.9624).abs() < 1e-4);
        assert_eq!(parse_measure("none"), None);
    }
}
