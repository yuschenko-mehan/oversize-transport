//! Граф внутрішніх водних шляхів (річки, канали, фарватери) з обмеженнями для барж і понтонів.
//!
//! Властивості — свої ключі або ключі OpenStreetMap (`waterway`, `CEMT`, `maxdraught`, `maxheight`,
//! `maxwidth`, `maxlength`, `lock`). Глибини змінюються з рівнем води, а судноплавство під час війни
//! обмежується розпорядженнями — тому на кожній ділянці зберігається джерело й позначка «закрито».

use crate::geojson::Feature;
use crate::graph::{distance_to_polyline_m, Graph, HasOverhead, LineAttrs};
use crate::overhead::OverheadItem;
use ot_core::LatLon;
use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct WaterAttrs {
    pub name: String,
    /// Клас водного шляху за CEMT (I…VII), якщо вказано.
    pub cemt: Option<String>,
    /// Найбільша осадка судна (гарантована глибина мінус запас під кілем), м.
    pub max_draught_m: Option<f64>,
    /// Найбільша ширина судна чи состава (шлюз, вузькість), м.
    pub max_beam_m: Option<f64>,
    /// Найбільша довжина судна чи состава (камера шлюзу), м.
    pub max_length_m: Option<f64>,
    /// Найменший підмостовий габарит над розрахунковим рівнем води, м.
    pub max_air_draught_m: Option<f64>,
    pub lock: bool,
    pub lock_name: Option<String>,
    /// Розвідний міст (проходи за розкладом).
    pub movable_bridge: bool,
    /// Ділянка закрита для судноплавства.
    pub closed: bool,
    pub closed_reason: Option<String>,
    pub overhead: Vec<OverheadItem>,
    pub region: Option<String>,
    pub source: String,
}

impl LineAttrs for WaterAttrs {
    fn from_feature(f: &Feature) -> Self {
        WaterAttrs {
            name: f
                .str_prop(&["name:uk", "name"])
                .unwrap_or_else(|| "водний шлях без назви".into()),
            cemt: f.str_prop(&["cemt", "CEMT"]),
            max_draught_m: f.num_prop(&["max_draught_m", "maxdraught"]),
            max_beam_m: f.num_prop(&["max_beam_m", "maxwidth"]),
            max_length_m: f.num_prop(&["max_length_m", "maxlength"]),
            max_air_draught_m: f.num_prop(&[
                "max_air_draught_m",
                "maxheight",
                "seamark:bridge:clearance_height",
            ]),
            lock: f.bool_prop(&["lock"]) || f.str_prop(&["waterway"]).as_deref() == Some("lock"),
            lock_name: f.str_prop(&["lock_name", "lock:name"]),
            movable_bridge: f.bool_prop(&["movable_bridge"]),
            closed: f.bool_prop(&["closed"]),
            closed_reason: f.str_prop(&["closed_reason"]),
            overhead: OverheadItem::list_from_feature(f),
            region: f.str_prop(&["region", "oblast"]),
            source: f.str_prop(&["source"]).unwrap_or_else(|| "невідомо".into()),
        }
    }

    fn restrict_to(&mut self, geometry: &[LatLon]) {
        self.overhead
            .retain(|o| distance_to_polyline_m(&o.at, geometry) < 80.0);
    }
}

impl HasOverhead for WaterAttrs {
    fn overhead_mut(&mut self) -> &mut Vec<OverheadItem> {
        &mut self.overhead
    }
}

pub type WaterNetwork = Graph<WaterAttrs>;

/// Габарити класу водного шляху за CEMT (резолюція ЄКМТ 1992 р.), для класів I–IV
/// (моторні судна й баржі; для Va і вище — лише з даних водного шляху).
/// Повертає (довжина, ширина, осадка, підмостовий габарит) — найменші значення з таблиці.
pub fn cemt_limits(class: &str) -> Option<(f64, f64, f64, f64)> {
    match class.trim().to_ascii_uppercase().as_str() {
        "I" => Some((38.5, 5.05, 1.8, 4.0)),
        "II" => Some((50.0, 6.6, 2.5, 4.0)),
        "III" => Some((67.0, 8.2, 2.5, 4.0)),
        "IV" => Some((80.0, 9.5, 2.5, 5.25)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_attrs() {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"waterway":"river","name":"Дніпро","maxdraught":"3.65","CEMT":"Va"},"geometry":{"type":"LineString","coordinates":[[30.5,50.4],[30.6,50.3]]}},
          {"type":"Feature","properties":{"waterway":"lock","name":"Шлюз","maxwidth":18,"maxlength":270,"closed":true,"closed_reason":"ремонт"},"geometry":{"type":"LineString","coordinates":[[30.6,50.3],[30.61,50.29]]}}
        ]}"#;
        let (f, _) = crate::geojson::parse(t).unwrap();
        let g = WaterNetwork::from_features(&f);
        let r = &g.edges[0].attrs;
        assert_eq!(r.max_draught_m, Some(3.65));
        assert_eq!(r.cemt.as_deref(), Some("Va"));
        let l = g.edges.iter().find(|e| e.attrs.lock).unwrap();
        assert_eq!(l.attrs.max_length_m, Some(270.0));
        assert!(l.attrs.closed);
        assert_eq!(cemt_limits("iv").unwrap().3, 5.25);
        assert!(cemt_limits("Va").is_none());
    }
}
