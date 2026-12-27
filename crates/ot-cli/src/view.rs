//! `oversize view` — офлайн-переглядач карти й маршруту в одному HTML-файлі.

use ot_community::kinds::{Measure, ReportKind};
use ot_community::store::Store;
use ot_core::{Error, Result};
use ot_documents::viewer::{viewer_html, Layer, LayerKind, ViewerOptions, ViewerStats};
use serde_json::{json, Value};
use std::path::Path;

fn read_geojson(path: &Path) -> Result<Value> {
    let s = std::fs::read_to_string(path)
        .map_err(|e| Error::invalid(format!("не вдалося прочитати {}: {e}", path.display())))?;
    Ok(serde_json::from_str(&s)?)
}

/// Чинні позначки водіїв як GeoJSON для карти. Ключ не створюється й нічого не надсилається.
pub fn community_geojson(dir: &Path, now: i64) -> Result<Value> {
    let store = Store::load(dir)?;
    let mut fs = Vec::new();
    for sc in store.scored("", now) {
        let b = &sc.report.body;
        let mut p = json!({
            "kind": b.kind.label_uk(),
            "advice": b.kind.advice_uk(),
            "confidence": format!("{:.0}% (+{} −{})", sc.confidence * 100.0, sc.confirms, sc.refutes),
            "precision_m": b.precision_m,
            "age": format!("{} год тому", ((now - b.created_at).max(0) / 3600)),
            "visibility": b.visibility.label_uk(),
            "stop": matches!(b.kind, ReportKind::ExplosiveSuspected | ReportKind::RoadClosed),
        });
        for m in &b.measures {
            match m {
                Measure::HeightCm(v) => p["height_m"] = json!(*v as f64 / 100.0),
                Measure::WidthCm(v) => p["width_m"] = json!(*v as f64 / 100.0),
                Measure::MassKg(v) => p["mass_t"] = json!(*v as f64 / 1000.0),
            }
        }
        if let Some(n) = &b.note {
            p["note"] = json!(n);
        }
        let loc = b.location();
        fs.push(json!({"type":"Feature","properties":p,
            "geometry":{"type":"Point","coordinates":[loc.lon, loc.lat]}}));
    }
    Ok(json!({"type":"FeatureCollection","features":fs}))
}

#[derive(Default)]
pub struct Sources<'a> {
    pub route: Option<&'a Path>,
    pub route_geojson: Option<Value>,
    pub roads: Option<&'a Path>,
    pub hazards: Option<&'a Path>,
    pub terrain: Option<&'a Path>,
    pub landmarks: Option<&'a Path>,
    pub community: Option<&'a Path>,
}

pub fn layers(src: &Sources, now: i64) -> Result<Vec<Layer>> {
    let mut out = Vec::new();
    let mut add = |name: &str, kind: LayerKind, v: Value| {
        out.push(Layer {
            name: name.into(),
            kind,
            geojson: v,
        })
    };
    if let Some(p) = src.hazards {
        add("Небезпечні зони", LayerKind::Hazards, read_geojson(p)?);
    }
    if let Some(p) = src.terrain {
        add(
            "Перешкоди поза дорогою",
            LayerKind::Terrain,
            read_geojson(p)?,
        );
    }
    if let Some(p) = src.roads {
        add("Дороги", LayerKind::Roads, read_geojson(p)?);
    }
    if let Some(p) = src.landmarks {
        add("Орієнтири", LayerKind::Landmarks, read_geojson(p)?);
    }
    if let Some(v) = &src.route_geojson {
        add("Маршрут", LayerKind::Route, v.clone());
    } else if let Some(p) = src.route {
        add("Маршрут", LayerKind::Route, read_geojson(p)?);
    }
    if let Some(d) = src.community {
        add(
            "Позначки водіїв",
            LayerKind::Community,
            community_geojson(d, now)?,
        );
    }
    Ok(out)
}

pub fn write(out: &Path, layers: &[Layer], o: &ViewerOptions) -> Result<ViewerStats> {
    let (html, st) = viewer_html(layers, o)?;
    if let Some(d) = out.parent() {
        if !d.as_os_str().is_empty() {
            std::fs::create_dir_all(d)?;
        }
    }
    std::fs::write(out, html)?;
    Ok(st)
}

pub fn community_notice(src: &Sources) -> Vec<String> {
    if src.community.is_some() {
        vec![ot_community::COMMUNITY_DISCLAIMER.to_string()]
    } else {
        Vec::new()
    }
}
