//! Офлайн-переглядач карти й маршруту: один HTML-файл без інтернету.
//!
//! Файл відкривається в будь-якому браузері на ноутбуці чи телефоні без мережі: усі дані (маршрут, дороги,
//! небезпечні зони, орієнтири, позначки водіїв) вбудовано у файл, підкладки з інтернету немає й не буде —
//! у колоні під РЕБ її однаково не завантажити, а запит тайлів видав би, де колона.
//! Це перший крок до мобільного застосунку: той самий набір шарів, що й у програмі.
//!
//! Дороги обрізаються до прямокутника навколо маршруту з запасом, координати округлюються до ~1 м,
//! щоб файл лишався малим навіть з імпортом OSM на всю область.

use ot_core::{Error, Result};
use ot_hazards::{HazardKind, MINE_DISCLAIMER};
use serde_json::{json, Value};

/// Що за шар — від цього залежить стиль і порядок малювання.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKind {
    /// Небезпечні зони (`hazards.geojson`): вибухонебезпечні — червоні, «виключено з маршруту».
    Hazards,
    /// Дороги (`roads.geojson` з імпорту OSM чи демо).
    Roads,
    /// Перешкоди поза дорогою, рельєф (`terrain.geojson`).
    Terrain,
    /// Орієнтири (`landmarks.geojson`).
    Landmarks,
    /// Маршрут з `oversize route --out` (лінія + споруди, де заміряти).
    Route,
    /// Позначки водіїв (`ot-community`), уже як GeoJSON.
    Community,
}

impl LayerKind {
    fn code(&self) -> &'static str {
        match self {
            LayerKind::Hazards => "hazards",
            LayerKind::Roads => "roads",
            LayerKind::Terrain => "terrain",
            LayerKind::Landmarks => "landmarks",
            LayerKind::Route => "route",
            LayerKind::Community => "community",
        }
    }

    /// Чи обрізати шар до ділянки навколо маршруту.
    fn clipped(&self) -> bool {
        matches!(
            self,
            LayerKind::Roads | LayerKind::Terrain | LayerKind::Landmarks
        )
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub name: String,
    pub kind: LayerKind,
    pub geojson: Value,
}

#[derive(Clone, Debug)]
pub struct ViewerOptions {
    pub title: String,
    /// Застереження, що завжди видно над картою (додаються до обов'язкових).
    pub notices: Vec<String>,
    /// Запас навколо маршруту для обрізання доріг, км. `None` — не обрізати.
    pub margin_km: Option<f64>,
}

impl Default for ViewerOptions {
    fn default() -> Self {
        Self {
            title: "Маршрут негабариту".into(),
            notices: Vec::new(),
            margin_km: Some(5.0),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewerStats {
    pub features: usize,
    /// Відкинуто як далекі від маршруту.
    pub clipped: usize,
}

type BBox = [f64; 4]; // мін. довгота, мін. широта, макс. довгота, макс. широта

fn walk_coords(g: &Value, f: &mut dyn FnMut(f64, f64)) {
    match g {
        Value::Array(a) if a.len() >= 2 && a[0].is_number() && a[1].is_number() => {
            if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                f(x, y);
            }
        }
        Value::Array(a) => a.iter().for_each(|v| walk_coords(v, f)),
        _ => {}
    }
}

fn round_coords(g: &mut Value) {
    match g {
        Value::Array(a) if a.len() >= 2 && a[0].is_number() && a[1].is_number() => {
            for v in a.iter_mut().take(2) {
                if let Some(x) = v.as_f64() {
                    *v = json!((x * 1e5).round() / 1e5);
                }
            }
            a.truncate(2);
        }
        Value::Array(a) => a.iter_mut().for_each(round_coords),
        _ => {}
    }
}

fn features(v: &Value) -> Vec<Value> {
    match v["type"].as_str() {
        Some("FeatureCollection") => v["features"].as_array().cloned().unwrap_or_default(),
        Some("Feature") => vec![v.clone()],
        Some(_) => vec![json!({"type": "Feature", "properties": {}, "geometry": v})],
        None => Vec::new(),
    }
}

fn route_bbox(layers: &[Layer]) -> Option<BBox> {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for l in layers.iter().filter(|l| l.kind == LayerKind::Route) {
        for f in features(&l.geojson) {
            walk_coords(&f["geometry"]["coordinates"], &mut |x, y| {
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            });
        }
    }
    b[0].is_finite().then_some(b)
}

fn expand(b: BBox, km: f64) -> BBox {
    let lat0 = (b[1] + b[3]) / 2.0;
    let dlat = km / 111.32;
    let dlon = km / (111.32 * lat0.to_radians().cos().max(0.05));
    [b[0] - dlon, b[1] - dlat, b[2] + dlon, b[3] + dlat]
}

fn touches(g: &Value, b: &BBox) -> bool {
    let mut hit = false;
    let mut fb = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    walk_coords(&g["coordinates"], &mut |x, y| {
        fb = [fb[0].min(x), fb[1].min(y), fb[2].max(x), fb[3].max(y)];
        if x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3] {
            hit = true;
        }
    });
    // довгий відрізок чи великий полігон може перетинати ділянку без вершин усередині
    hit || (fb[0] <= b[2] && fb[2] >= b[0] && fb[1] <= b[3] && fb[3] >= b[1] && {
        let span = (fb[2] - fb[0]).max(fb[3] - fb[1]);
        span < 5.0
    })
}

/// Безпечне вбудовування JSON у `<script>`: жоден рядок з даних не закриє тег.
fn embed_json(v: &Value) -> Result<String> {
    Ok(serde_json::to_string(v)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029"))
}

fn html_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Готує шари: обрізає, округлює, позначає вибухонебезпечні зони. Окремо від HTML — для тестів і інших клієнтів.
pub fn prepare(layers: &[Layer], o: &ViewerOptions) -> (Value, ViewerStats) {
    let clip = o
        .margin_km
        .and_then(|km| route_bbox(layers).map(|b| expand(b, km)));
    let mut stats = ViewerStats::default();
    let mut attributions: Vec<String> = Vec::new();
    let mut add_attr = |s: &str| {
        let s = s.trim();
        if !s.is_empty() && !attributions.iter().any(|a| a == s) {
            attributions.push(s.to_string());
        }
    };
    let mut out = Vec::new();
    let mut explosive = false;
    for l in layers {
        if let Some(a) = l.geojson["attribution"].as_str() {
            add_attr(a);
        }
        let mut fs = Vec::new();
        for mut f in features(&l.geojson) {
            if !f["geometry"].is_object() {
                continue;
            }
            if let (Some(b), true) = (&clip, l.kind.clipped()) {
                if !touches(&f["geometry"], b) {
                    stats.clipped += 1;
                    continue;
                }
            }
            round_coords(&mut f["geometry"]["coordinates"]);
            if !f["properties"].is_object() {
                f["properties"] = json!({});
            }
            if let Some(a) = f["properties"]["attribution"].as_str().map(String::from) {
                add_attr(&a);
            }
            if l.kind == LayerKind::Hazards {
                let k = HazardKind::parse(
                    f["properties"]["kind"]
                        .as_str()
                        .or(f["properties"]["type"].as_str())
                        .unwrap_or(""),
                );
                f["properties"]["_explosive"] = json!(k.is_explosive());
                f["properties"]["_label"] = json!(k.label_uk());
                explosive |= k.is_explosive();
            }
            fs.push(f);
        }
        stats.features += fs.len();
        out.push(json!({"name": l.name, "kind": l.kind.code(), "features": fs}));
    }
    let mut notices = vec![
        "Карта для огляду, не для керування: висоту мостів і дротів заміряйте лідаром на місці."
            .to_string(),
    ];
    if explosive || layers.iter().any(|l| l.kind == LayerKind::Hazards) {
        notices.push(MINE_DISCLAIMER.to_string());
    }
    notices.extend(o.notices.iter().cloned());
    let data = json!({"layers": out, "notices": notices, "attribution": attributions});
    (data, stats)
}

/// Складає HTML-файл переглядача. Без зовнішніх скриптів, шрифтів і запитів у мережу.
pub fn viewer_html(layers: &[Layer], o: &ViewerOptions) -> Result<(String, ViewerStats)> {
    if layers.iter().all(|l| features(&l.geojson).is_empty()) {
        return Err(Error::invalid("немає що показати: усі шари порожні"));
    }
    let (data, stats) = prepare(layers, o);
    let html = TEMPLATE
        .replace("__TITLE__", &html_text(&o.title.replace("__DATA__", "")))
        .replace("__DATA__", &embed_json(&data)?);
    Ok((html, stats))
}

const TEMPLATE: &str = include_str!("viewer_template.html");

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> Layer {
        Layer {
            name: "Маршрут".into(),
            kind: LayerKind::Route,
            geojson: json!({"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"name":"маршрут","attribution":"© OpenStreetMap contributors"},
                 "geometry":{"type":"LineString","coordinates":[[30.5,50.4],[30.6,50.5]]}},
                {"type":"Feature","properties":{"kind":"міст","detail":"заміряти лідаром"},
                 "geometry":{"type":"Point","coordinates":[30.55,50.45]}}]}),
        }
    }

    fn roads() -> Layer {
        Layer {
            name: "Дороги".into(),
            kind: LayerKind::Roads,
            geojson: json!({"type":"FeatureCollection","attribution":"OSM ODbL","features":[
                {"type":"Feature","properties":{"name":"поруч","highway":"primary"},
                 "geometry":{"type":"LineString","coordinates":[[30.501234567,50.401234567,120.0],[30.52,50.42]]}},
                {"type":"Feature","properties":{"name":"Львів","highway":"trunk"},
                 "geometry":{"type":"LineString","coordinates":[[24.0,49.8],[24.1,49.9]]}}]}),
        }
    }

    #[test]
    fn clips_far_roads_and_rounds() {
        let (data, st) = prepare(&[roads(), route()], &ViewerOptions::default());
        assert_eq!(st.clipped, 1);
        let rs = &data["layers"][0]["features"];
        assert_eq!(rs.as_array().unwrap().len(), 1);
        assert_eq!(
            rs[0]["geometry"]["coordinates"][0],
            json!([30.50123, 50.40123])
        );
        let attr = data["attribution"].as_array().unwrap();
        assert_eq!(attr.len(), 2);
    }

    #[test]
    fn no_clip_without_route_or_margin() {
        let (_, st) = prepare(&[roads()], &ViewerOptions::default());
        assert_eq!((st.features, st.clipped), (2, 0));
        let o = ViewerOptions {
            margin_km: None,
            ..ViewerOptions::default()
        };
        assert_eq!(prepare(&[roads(), route()], &o).1.clipped, 0);
    }

    #[test]
    fn mine_zones_marked_and_disclaimer_shown() {
        let hz = Layer {
            name: "Небезпечні зони".into(),
            kind: LayerKind::Hazards,
            geojson: json!({"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"kind":"mine_suspected","id":"z1"},
                 "geometry":{"type":"Polygon","coordinates":[[[30.5,50.4],[30.51,50.4],[30.51,50.41],[30.5,50.4]]]}},
                {"type":"Feature","properties":{"kind":"forest"},
                 "geometry":{"type":"Polygon","coordinates":[[[30.5,50.4],[30.51,50.4],[30.51,50.41],[30.5,50.4]]]}}]}),
        };
        let (data, _) = prepare(&[hz, route()], &ViewerOptions::default());
        let f = &data["layers"][0]["features"];
        assert_eq!(f[0]["properties"]["_explosive"], json!(true));
        assert_eq!(f[1]["properties"]["_explosive"], json!(false));
        let n: Vec<&str> = data["notices"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(n.contains(&MINE_DISCLAIMER));
    }

    #[test]
    fn html_is_offline_and_cannot_be_broken_by_names() {
        let evil = Layer {
            name: "Дороги".into(),
            kind: LayerKind::Roads,
            geojson: json!({"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"name":"</script><script>alert(1)</script>"},
                 "geometry":{"type":"LineString","coordinates":[[30.5,50.4],[30.6,50.5]]}}]}),
        };
        let (html, _) = viewer_html(
            &[evil, route()],
            &ViewerOptions {
                title: "<b>Т</b>".into(),
                ..ViewerOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            html.matches("</script>").count(),
            2,
            "лише власні теги скриптів"
        );
        assert!(!html.contains("<b>Т</b>"));
        // жодних звернень у мережу
        for bad in [
            "http://",
            "https://",
            "src=",
            "@import",
            "fetch(",
            "XMLHttpRequest",
        ] {
            assert!(!html.contains(bad), "у шаблоні є {bad}");
        }
    }

    #[test]
    fn empty_layers_refused() {
        let e = Layer {
            name: "x".into(),
            kind: LayerKind::Roads,
            geojson: json!({"type":"FeatureCollection","features":[]}),
        };
        assert!(viewer_html(&[e], &ViewerOptions::default()).is_err());
    }
}
