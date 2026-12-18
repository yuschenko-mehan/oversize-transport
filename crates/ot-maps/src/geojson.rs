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

fn coord(v: &Value) -> Result<LatLon> {
    let a = v
        .as_array()
        .ok_or_else(|| Error::invalid("координата має бути масивом"))?;
    let lon = a
        .first()
        .and_then(Value::as_f64)
        .ok_or_else(|| Error::invalid("немає довготи"))?;
    let lat = a
        .get(1)
        .and_then(Value::as_f64)
        .ok_or_else(|| Error::invalid("немає широти"))?;
    Ok(LatLon::new(lat, lon))
}

fn line(v: &Value) -> Result<Vec<LatLon>> {
    v.as_array()
        .ok_or_else(|| Error::invalid("очікую масив координат"))?
        .iter()
        .map(coord)
        .collect()
}

fn rings(v: &Value) -> Result<Vec<Vec<LatLon>>> {
    v.as_array()
        .ok_or_else(|| Error::invalid("очікую масив кілець"))?
        .iter()
        .map(line)
        .collect()
}

fn geometry(v: &Value) -> Result<Geometry> {
    let t = v
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid("геометрія без type"))?;
    let c = v
        .get("coordinates")
        .ok_or_else(|| Error::invalid("геометрія без coordinates"))?;
    Ok(match t {
        "Point" => Geometry::Point(coord(c)?),
        "LineString" => Geometry::LineString(line(c)?),
        "MultiLineString" => Geometry::MultiLineString(rings(c)?),
        "Polygon" => Geometry::Polygon(rings(c)?),
        "MultiPolygon" => Geometry::MultiPolygon(
            c.as_array()
                .ok_or_else(|| Error::invalid("MultiPolygon"))?
                .iter()
                .map(rings)
                .collect::<Result<_>>()?,
        ),
        other => {
            return Err(Error::invalid(format!(
                "тип геометрії {other} не підтримується"
            )))
        }
    })
}

/// Розбирає FeatureCollection, Feature або окрему геометрію. Об'єкти з непідтримуваною
/// геометрією пропускаються, їх кількість повертається другим значенням.
pub fn parse(text: &str) -> Result<(Vec<Feature>, usize)> {
    let v: Value = serde_json::from_str(text)?;
    let items: Vec<&Value> = match v.get("type").and_then(Value::as_str) {
        Some("FeatureCollection") => v
            .get("features")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default(),
        Some("Feature") => vec![&v],
        _ => {
            return Err(Error::invalid(
                "очікую GeoJSON FeatureCollection або Feature",
            ))
        }
    };
    let mut out = Vec::new();
    let mut skipped = 0;
    for f in items {
        let Some(g) = f.get("geometry").filter(|g| !g.is_null()) else {
            skipped += 1;
            continue;
        };
        match geometry(g) {
            Ok(geometry) => out.push(Feature {
                id: f.get("id").map(|i| {
                    i.as_str()
                        .map(String::from)
                        .unwrap_or_else(|| i.to_string())
                }),
                geometry,
                properties: f
                    .get("properties")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
            }),
            Err(_) => skipped += 1,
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
