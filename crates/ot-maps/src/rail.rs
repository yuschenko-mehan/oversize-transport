//! Залізничний граф з обмеженнями для негабаритних і великовагових вантажів.
//!
//! Властивості лінії — свої ключі або ключі OpenStreetMap (`gauge`, `electrified`, `voltage`,
//! `frequency`, `usage`, `service`, `bridge`, `tunnel`, `maxaxleload`). Висота контактного проводу
//! й габарит наближення будівель в OSM майже ніколи не вказані: їх знає власник інфраструктури
//! (в Україні — АТ «Укрзалізниця»), тож невідоме значення означає «уточнити», а не «можна».

use crate::geojson::Feature;
use crate::graph::{distance_to_polyline_m, Graph, HasOverhead, LineAttrs};
use crate::overhead::{osm_voltage_kv, OverheadItem};
use ot_core::LatLon;
use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct RailAttrs {
    pub name: String,
    /// Ширина колії, мм (1520 — Україна, 1435 — ЄС). Невідомо — `None`.
    pub gauge_mm: Option<u32>,
    pub electrified: bool,
    /// Напруга контактної мережі, кВ.
    pub voltage_kv: Option<f64>,
    /// Постійний струм (frequency=0 в OSM).
    pub dc: Option<bool>,
    /// Висота контактного проводу над головкою рейки, м (від власника інфраструктури).
    pub contact_wire_height_m: Option<f64>,
    /// Найменша висота споруди над головкою рейки (тунель, міст, шляхопровід над колією), м.
    pub max_height_m: Option<f64>,
    /// Найменша ширина споруди (габарит наближення), м.
    pub max_width_m: Option<f64>,
    /// Допустиме навантаження на вісь, т.
    pub max_axle_t: Option<f64>,
    pub bridge: bool,
    pub tunnel: bool,
    /// main, branch, industrial, military, tourism…
    pub usage: Option<String>,
    /// siding, yard, spur, crossover…
    pub service: Option<String>,
    /// Лінія закрита для руху (disused/abandoned або позначка власника).
    pub closed: bool,
    pub closed_reason: Option<String>,
    /// Перешкоди над колією (ЛЕП, мости, кабелі) поруч із цим шматком.
    pub overhead: Vec<OverheadItem>,
    pub region: Option<String>,
    pub operator: Option<String>,
    pub source: String,
}

impl LineAttrs for RailAttrs {
    fn from_feature(f: &Feature) -> Self {
        let railway = f.str_prop(&["railway"]).unwrap_or_default();
        let electrified = f.bool_prop(&["electrified_bool"])
            || matches!(
                f.str_prop(&["electrified"]).as_deref(),
                Some("contact_line" | "yes" | "true" | "rail")
            );
        let voltage_kv = f
            .num_prop(&["voltage_kv"])
            .or_else(|| f.str_prop(&["voltage"]).as_deref().and_then(osm_voltage_kv));
        let dc = f
            .str_prop(&["current"])
            .map(|c| c.eq_ignore_ascii_case("dc"))
            .or_else(|| f.num_prop(&["frequency"]).map(|x| x == 0.0));
        let closed = f.bool_prop(&["closed"])
            || matches!(
                railway.as_str(),
                "disused" | "abandoned" | "razed" | "construction" | "proposed"
            );
        RailAttrs {
            name: f
                .str_prop(&["name:uk", "name", "ref"])
                .unwrap_or_else(|| "залізниця без назви".into()),
            gauge_mm: f
                .str_prop(&["gauge_mm", "gauge"])
                .and_then(|g| g.split(';').next()?.trim().parse::<u32>().ok()),
            electrified,
            voltage_kv,
            dc,
            contact_wire_height_m: f.num_prop(&["contact_wire_height_m"]),
            max_height_m: f.num_prop(&["max_height_m", "maxheight"]),
            max_width_m: f.num_prop(&["max_width_m", "maxwidth"]),
            max_axle_t: f.num_prop(&["max_axle_t", "maxaxleload"]),
            bridge: f.bool_prop(&["bridge"]),
            tunnel: f.bool_prop(&["tunnel"]),
            usage: f.str_prop(&["usage"]),
            service: f.str_prop(&["service"]),
            closed,
            closed_reason: f.str_prop(&["closed_reason"]),
            overhead: OverheadItem::list_from_feature(f),
            region: f.str_prop(&["region", "oblast"]),
            operator: f.str_prop(&["operator"]),
            source: f.str_prop(&["source"]).unwrap_or_else(|| "невідомо".into()),
        }
    }

    fn restrict_to(&mut self, geometry: &[LatLon]) {
        self.overhead
            .retain(|o| distance_to_polyline_m(&o.at, geometry) < 40.0);
    }
}

impl HasOverhead for RailAttrs {
    fn overhead_mut(&mut self) -> &mut Vec<OverheadItem> {
        &mut self.overhead
    }
}

pub type RailNetwork = Graph<RailAttrs>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_attrs_from_osm_tags() {
        let t = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"railway":"rail","name":"Київ — Миронівка","gauge":"1520","electrified":"contact_line","voltage":"3000","frequency":"0","usage":"main",
            "overhead":[{"kind":"power_line","lat":50.0,"lon":30.05,"voltage_kv":330},{"kind":"power_line","lat":50.0,"lon":30.15}]},
           "geometry":{"type":"LineString","coordinates":[[30.0,50.0],[30.1,50.0],[30.2,50.0]]}},
          {"type":"Feature","properties":{"railway":"rail","name":"Відгалуження","gauge":"1520"},"geometry":{"type":"LineString","coordinates":[[30.1,50.0],[30.1,50.1]]}},
          {"type":"Feature","properties":{"railway":"disused","name":"Стара гілка"},"geometry":{"type":"LineString","coordinates":[[30.2,50.0],[30.3,50.0]]}}
        ]}"#;
        let (f, _) = crate::geojson::parse(t).unwrap();
        let g = RailNetwork::from_features(&f);
        let main: Vec<_> = g
            .edges
            .iter()
            .filter(|e| e.attrs.name == "Київ — Миронівка")
            .collect();
        assert_eq!(main.len(), 4);
        let a = &main[0].attrs;
        assert_eq!(a.gauge_mm, Some(1520));
        assert!(a.electrified && a.dc == Some(true));
        assert_eq!(a.voltage_kv, Some(3.0));
        // кожен шматок отримав лише «свою» ЛЕП
        assert!(main.iter().all(|e| e.attrs.overhead.len() == 1));
        assert!(g.edges.iter().any(|e| e.attrs.closed));
    }
}
