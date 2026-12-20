//! Схема маршруту у SVG: лінія маршруту, споруди, зони небезпеки.

use ot_core::{LatLon, LocalFrame};
use ot_hazards::HazardIndex;
use ot_routing::RoutePlan;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// (вибухонебезпечна?, кільце в метрах, підпис)
type ZoneRing = (bool, Vec<(f64, f64)>, String);

pub fn route_svg(plan: &RoutePlan, hazards: Option<&HazardIndex>) -> String {
    let (w, h, pad) = (900.0, 650.0, 40.0);
    let frame = LocalFrame::new(plan.from);
    let mut pts: Vec<(f64, f64)> = plan.polyline.iter().map(|p| frame.to_xy(p)).collect();
    let hz_rings: Vec<ZoneRing> = hazards
        .map(|hz| {
            hz.zones
                .iter()
                .flat_map(|z| {
                    z.rings.iter().map(move |r| {
                        (
                            z.kind.is_explosive(),
                            r.iter().map(|p| frame.to_xy(p)).collect::<Vec<_>>(),
                            z.kind.label_uk().to_string(),
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let access: Vec<Vec<(f64, f64)>> = plan
        .access
        .iter()
        .map(|a| a.polyline.iter().map(|p| frame.to_xy(p)).collect())
        .collect();
    let all: Vec<(f64, f64)> = pts
        .iter()
        .cloned()
        .chain(hz_rings.iter().flat_map(|r| r.1.iter().cloned()))
        .chain(access.iter().flatten().cloned())
        .collect();
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in &all {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let scale = ((w - 2.0 * pad) / (x1 - x0).max(1.0)).min((h - 2.0 * pad) / (y1 - y0).max(1.0));
    let tr = |p: (f64, f64)| (pad + (p.0 - x0) * scale, h - pad - (p.1 - y0) * scale);
    let mut s = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{}\" viewBox=\"0 0 {w} {}\" font-family=\"sans-serif\" font-size=\"12\">\n", h + 60.0, h + 60.0);
    s.push_str("<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n");
    for (explosive, ring, label) in &hz_rings {
        let d: Vec<String> = ring
            .iter()
            .map(|p| tr(*p))
            .map(|(x, y)| format!("{x:.1},{y:.1}"))
            .collect();
        let (fill, stroke) = if *explosive {
            ("#ff000033", "#c00000")
        } else {
            ("#2e7d3233", "#2e7d32")
        };
        s.push_str(&format!("<polygon points=\"{}\" fill=\"{fill}\" stroke=\"{stroke}\"><title>{}</title></polygon>\n", d.join(" "), esc(label)));
    }
    pts.dedup();
    let d: Vec<String> = pts
        .iter()
        .map(|p| tr(*p))
        .map(|(x, y)| format!("{x:.1},{y:.1}"))
        .collect();
    s.push_str(&format!(
        "<polyline points=\"{}\" fill=\"none\" stroke=\"#1565c0\" stroke-width=\"4\"/>\n",
        d.join(" ")
    ));
    for (a, plan_a) in access.iter().zip(&plan.access) {
        let d: Vec<String> = a
            .iter()
            .map(|p| tr(*p))
            .map(|(x, y)| format!("{x:.1},{y:.1}"))
            .collect();
        s.push_str(&format!(
            "<polyline points=\"{}\" fill=\"none\" stroke=\"#8d6e63\" stroke-width=\"3\" stroke-dasharray=\"8 5\"><title>{}</title></polyline>\n",
            d.join(" "),
            esc(&format!("під'їзд поза дорогою ({}), умовно: {:.0} м", plan_a.label, plan_a.length_m))
        ));
    }
    let mark = |s: &mut String, p: LatLon, color: &str, label: &str| {
        let (x, y) = tr(frame.to_xy(&p));
        s.push_str(&format!("<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"6\" fill=\"{color}\"/><text x=\"{:.1}\" y=\"{:.1}\">{}</text>\n", x + 8.0, y - 8.0, esc(label)));
    };
    mark(&mut s, plan.polyline[0], "#2e7d32", "Початок");
    mark(
        &mut s,
        *plan.polyline.last().expect("маршрут непорожній"),
        "#c62828",
        "Кінець",
    );
    for (i, st) in plan.structures.iter().enumerate() {
        mark(
            &mut s,
            st.location,
            "#ef6c00",
            &format!("{}: {}", i + 1, st.kind),
        );
    }
    s.push_str(&format!(
        "<text x=\"{pad}\" y=\"{:.0}\" font-size=\"13\">ЧЕРНЕТКА схеми. Довжина {:.1} км. Червоні зони — відомі зони мінної небезпеки (виключені). Відсутність зони не означає безпеки.{}</text>\n",
        h + 30.0,
        plan.length_m / 1000.0,
        if plan.access.is_empty() {
            ""
        } else {
            " Пунктир — під'їзд поза дорогою, лише умовно."
        }
    ));
    if !plan.attribution.is_empty() {
        let short: Vec<&str> = plan
            .attribution
            .iter()
            .map(|a| {
                if a.contains("OpenStreetMap") {
                    ot_maps::attribution::OSM_SHORT
                } else if a.contains("WorldCover") {
                    ot_maps::attribution::WORLDCOVER_SHORT
                } else if a.contains("EC JRC") {
                    ot_maps::attribution::JRC_GSW_SHORT
                } else if a.contains("Copernicus DEM") {
                    ot_maps::attribution::COPERNICUS_DEM_SHORT
                } else {
                    a.as_str()
                }
            })
            .collect();
        s.push_str(&format!(
            "<text x=\"{pad}\" y=\"{:.0}\" font-size=\"11\" fill=\"#555\">Карта: {}</text>\n",
            h + 50.0,
            esc(&short.join("; "))
        ));
    }
    s.push_str("</svg>\n");
    s
}
