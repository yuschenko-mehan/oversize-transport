//! Точки перевантаження між дорогою, залізницею й водою: станції з рампами, порти й причали з кранами.
//!
//! Файл — GeoJSON з точками. Дані про крани й рампи мають підтвердити власники: позначка
//! `verified=false` (наприклад, для кандидатів з імпорту OSM) означає «перевірити до планування».

use crate::geojson::{Feature, Geometry};
use ot_core::{LatLon, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Road,
    Rail,
    Water,
}

impl Mode {
    pub fn label_uk(&self) -> &'static str {
        match self {
            Mode::Road => "дорога",
            Mode::Rail => "залізниця",
            Mode::Water => "вода",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim().to_lowercase().as_str() {
            "road" | "дорога" | "auto" => Some(Mode::Road),
            "rail" | "залізниця" | "railway" => Some(Mode::Rail),
            "water" | "вода" | "river" | "port" => Some(Mode::Water),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentKind {
    /// Стріловий кран (портальний, автокран терміналу).
    Crane,
    /// Козловий кран.
    GantryCrane,
    /// Плавучий кран.
    FloatingCrane,
    /// Торцева рампа (заїзд техніки своїм ходом на платформу).
    EndRamp,
    /// Бокова рампа.
    SideRamp,
    /// Рампа ро-ро (заїзд автопоїзда на баржу чи пором).
    RoRoRamp,
    Other,
}

impl EquipmentKind {
    pub fn label_uk(&self) -> &'static str {
        match self {
            EquipmentKind::Crane => "кран",
            EquipmentKind::GantryCrane => "козловий кран",
            EquipmentKind::FloatingCrane => "плавучий кран",
            EquipmentKind::EndRamp => "торцева рампа",
            EquipmentKind::SideRamp => "бокова рампа",
            EquipmentKind::RoRoRamp => "рампа ро-ро",
            EquipmentKind::Other => "інше обладнання",
        }
    }

    pub fn is_crane(&self) -> bool {
        matches!(
            self,
            EquipmentKind::Crane | EquipmentKind::GantryCrane | EquipmentKind::FloatingCrane
        )
    }

    fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "crane" | "portal_crane" | "mobile_crane" | "кран" => EquipmentKind::Crane,
            "gantry_crane" | "gantry" => EquipmentKind::GantryCrane,
            "floating_crane" => EquipmentKind::FloatingCrane,
            "end_ramp" | "ramp" => EquipmentKind::EndRamp,
            "side_ramp" => EquipmentKind::SideRamp,
            "roro_ramp" | "ro_ro_ramp" | "ro-ro" | "roro" => EquipmentKind::RoRoRamp,
            _ => EquipmentKind::Other,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Equipment {
    pub kind: EquipmentKind,
    /// Вантажопідйомність крана або допустима маса на рампі, т (невідомо — `None`).
    pub capacity_t: Option<f64>,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Terminal {
    pub id: String,
    pub name: String,
    pub at: LatLon,
    pub modes: Vec<Mode>,
    /// Колії на терміналі, мм (1520, 1435) — для перевантаження на межі колій.
    pub gauges_mm: Vec<u32>,
    pub equipment: Vec<Equipment>,
    /// Найбільша осадка судна біля причалу, м.
    pub quay_max_draught_m: Option<f64>,
    /// Підтверджено власником (false — кандидат, перевірити).
    pub verified: bool,
    pub operator: Option<String>,
    pub source: String,
    pub note: String,
}

impl Terminal {
    pub fn has(&self, m: Mode) -> bool {
        self.modes.contains(&m)
    }

    pub fn from_feature(f: &Feature, n: usize) -> Option<Self> {
        let at = match &f.geometry {
            Geometry::Point(p) => *p,
            Geometry::Polygon(r) if !r.is_empty() && !r[0].is_empty() => centroid(&r[0]),
            _ => return None,
        };
        let list = |k: &str| -> Vec<String> {
            match f.properties.get(k) {
                Some(Value::Array(a)) => a
                    .iter()
                    .filter_map(|v| match v {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect(),
                Some(Value::String(s)) => {
                    s.split([';', ',']).map(|x| x.trim().to_string()).collect()
                }
                Some(Value::Number(n)) => vec![n.to_string()],
                _ => Vec::new(),
            }
        };
        let modes: Vec<Mode> = list("modes")
            .iter()
            .filter_map(|s| Mode::parse(s))
            .collect();
        let equipment = match f.properties.get("equipment") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|v| {
                    let o = v.as_object()?;
                    Some(Equipment {
                        kind: EquipmentKind::parse(o.get("kind")?.as_str()?),
                        capacity_t: o.get("capacity_t").and_then(|v| match v {
                            Value::Number(n) => n.as_f64(),
                            Value::String(s) => crate::geojson::parse_measure(s),
                            _ => None,
                        }),
                        note: o
                            .get("note")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string(),
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        Some(Terminal {
            id: f
                .str_prop(&["id"])
                .or_else(|| f.id.clone())
                .unwrap_or_else(|| format!("T{n}")),
            name: f
                .str_prop(&["name:uk", "name"])
                .unwrap_or_else(|| format!("термінал {n}")),
            at,
            modes,
            gauges_mm: list("gauges_mm")
                .iter()
                .filter_map(|s| s.parse().ok())
                .collect(),
            equipment,
            quay_max_draught_m: f.num_prop(&["quay_max_draught_m"]),
            verified: f.bool_prop(&["verified"]),
            operator: f.str_prop(&["operator"]),
            source: f.str_prop(&["source"]).unwrap_or_else(|| "невідомо".into()),
            note: f.str_prop(&["note"]).unwrap_or_default(),
        })
    }

    pub fn to_feature_json(&self) -> Value {
        serde_json::json!({
            "type": "Feature",
            "geometry": {"type": "Point", "coordinates": [self.at.lon, self.at.lat]},
            "properties": {
                "id": self.id,
                "name": self.name,
                "modes": self.modes,
                "gauges_mm": self.gauges_mm,
                "equipment": self.equipment,
                "quay_max_draught_m": self.quay_max_draught_m,
                "verified": self.verified,
                "operator": self.operator,
                "source": self.source,
                "note": self.note,
            }
        })
    }
}

fn centroid(ring: &[LatLon]) -> LatLon {
    let n = ring.len() as f64;
    LatLon::new(
        ring.iter().map(|p| p.lat).sum::<f64>() / n,
        ring.iter().map(|p| p.lon).sum::<f64>() / n,
    )
}

pub fn terminals_from_features(features: &[Feature]) -> Vec<Terminal> {
    features
        .iter()
        .enumerate()
        .filter_map(|(i, f)| Terminal::from_feature(f, i + 1))
        .collect()
}

pub fn load_terminals(path: &std::path::Path) -> Result<Vec<Terminal>> {
    let (f, _) = crate::geojson::load(path)?;
    Ok(terminals_from_features(&f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_from_geojson() {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"id":"port","name":"Порт","modes":["road","water","rail"],"gauges_mm":"1520",
            "equipment":[{"kind":"crane","capacity_t":40},{"kind":"roro_ramp","capacity_t":"80 t"}],"verified":true,"quay_max_draught_m":3.5},
           "geometry":{"type":"Point","coordinates":[30.52,50.47]}}
        ]}"#;
        let (f, _) = crate::geojson::parse(t).unwrap();
        let ts = terminals_from_features(&f);
        assert_eq!(ts.len(), 1);
        let p = &ts[0];
        assert!(p.has(Mode::Water) && p.has(Mode::Rail) && p.verified);
        assert_eq!(p.gauges_mm, vec![1520]);
        assert_eq!(p.equipment[1].kind, EquipmentKind::RoRoRamp);
        assert_eq!(p.equipment[1].capacity_t, Some(80.0));
        let back = terminals_from_features(&[{
            let v = p.to_feature_json();
            crate::geojson::parse(
                &serde_json::json!({"type":"FeatureCollection","features":[v]}).to_string(),
            )
            .unwrap()
            .0
            .remove(0)
        }]);
        assert_eq!(back[0].equipment.len(), 2);
    }
}
