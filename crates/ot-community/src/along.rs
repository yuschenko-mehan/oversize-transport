//! Позначки вздовж маршруту → попередження.
//!
//! Позначки водіїв **не змінюють маршрут автоматично**: фальшива позначка «дорога закрита» не повинна
//! перенаправити колону, а фальшива «усе чисто» не існує як вид. Водій бачить попередження й вирішує сам.
//! Нічого не надсилається: перевірка йде лише по локальному сховищу.

use crate::kinds::Measure;
use crate::store::Store;
use ot_core::{LatLon, LocalFrame};
use serde::Serialize;

pub const COMMUNITY_DISCLAIMER: &str = "Позначки водіїв не перевірені офіційно: вони лише попереджають і не змінюють маршрут автоматично. \
Відсутність позначки не означає, що дорога вільна чи безпечна. Система не виявляє мін і не позначає ділянки безпечними.";

#[derive(Clone, Debug, Serialize)]
pub struct AlertOptions {
    /// Ширина смуги пошуку від осі маршруту, м (додається до точності позначки).
    pub corridor_m: f64,
    /// Позначки з меншою впевненістю не показуються (крім підозрілих предметів).
    pub min_confidence: f64,
    pub convoy_height_m: Option<f64>,
    pub convoy_width_m: Option<f64>,
    pub convoy_mass_t: Option<f64>,
    pub height_margin_m: f64,
    pub width_margin_m: f64,
}

impl Default for AlertOptions {
    fn default() -> Self {
        Self {
            corridor_m: 150.0,
            min_confidence: 0.2,
            convoy_height_m: None,
            convoy_width_m: None,
            convoy_mass_t: None,
            height_margin_m: 0.1,
            width_margin_m: 0.5,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RouteAlert {
    /// Відстань від початку маршруту, км.
    pub km: f64,
    /// Відстань від осі маршруту, м.
    pub off_route_m: f64,
    pub kind: crate::kinds::ReportKind,
    pub confidence: f64,
    pub confirms: usize,
    pub refutes: usize,
    /// Виміряне водіями менше за габарит автопоїзда: зупинитися й заміряти (не «об'їзд автоматично»).
    pub stop: bool,
    pub text: String,
    pub report_id: String,
}

/// Найближча точка ламаної: (відстань від осі, м; відстань від початку, м).
fn nearest_on_polyline(poly: &[LatLon], p: LatLon) -> Option<(f64, f64)> {
    if poly.is_empty() {
        return None;
    }
    if poly.len() == 1 {
        return Some((poly[0].haversine_m(&p), 0.0));
    }
    let mut best: Option<(f64, f64)> = None;
    let mut along = 0.0;
    for w in poly.windows(2) {
        // локальна площина з центром на початку відрізка — точно для будь-якої довжини маршруту
        let f = LocalFrame::new(w[0]);
        let (bx, by) = f.to_xy(&w[1]);
        let (px, py) = f.to_xy(&p);
        let len2 = bx * bx + by * by;
        let t = if len2 > 0.0 {
            ((px * bx + py * by) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (dx, dy) = (px - t * bx, py - t * by);
        let d = (dx * dx + dy * dy).sqrt();
        let seg = len2.sqrt();
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, along + t * seg));
        }
        along += seg;
    }
    best
}

/// Попередження з позначок уздовж маршруту, від початку до кінця.
pub fn alerts_along(
    store: &Store,
    poly: &[LatLon],
    o: &AlertOptions,
    me: &str,
    now: i64,
) -> Vec<RouteAlert> {
    let mut out = Vec::new();
    for s in store.scored(me, now) {
        let b = &s.report.body;
        if s.confidence < o.min_confidence && b.kind.refutable() {
            continue;
        }
        let Some((off, along)) = nearest_on_polyline(poly, b.location()) else {
            continue;
        };
        if off > o.corridor_m + b.precision_m as f64 {
            continue;
        }
        let mut stop = false;
        let mut details: Vec<String> = Vec::new();
        for m in &b.measures {
            let (below, desc) = match *m {
                Measure::HeightCm(v) => {
                    let h = v as f64 / 100.0;
                    let lim = o.convoy_height_m.map(|c| c + o.height_margin_m);
                    (lim.is_some_and(|l| h < l), m.describe_uk())
                }
                Measure::WidthCm(v) => {
                    let w = v as f64 / 100.0;
                    let lim = o.convoy_width_m.map(|c| c + o.width_margin_m);
                    (
                        lim.is_some_and(|l| w < l),
                        format!("ширина проїзду {w:.2} м"),
                    )
                }
                Measure::MassKg(v) => {
                    let t = v as f64 / 1000.0;
                    (o.convoy_mass_t.is_some_and(|c| c > t), m.describe_uk())
                }
            };
            if below {
                stop = true;
                details.push(format!("{desc} — менше за ваш автопоїзд"));
            } else {
                details.push(desc);
            }
        }
        let who = if s.mine {
            "моя позначка"
        } else {
            "позначка водія"
        };
        let mut text = format!("{}: {}", b.kind.label_uk(), who);
        if !details.is_empty() {
            text.push_str(&format!(" ({})", details.join(", ")));
        }
        if s.confirms + s.refutes > 0 {
            text.push_str(&format!(
                ", підтвердили {}, спростували {}",
                s.confirms, s.refutes
            ));
        }
        text.push_str(&format!(", впевненість {:.0}%. ", s.confidence * 100.0));
        if stop {
            text.push_str("СТОП перед місцем. ");
        }
        let advice = b.kind.advice_uk();
        let mut ch = advice.chars();
        if let Some(first) = ch.next() {
            text.extend(first.to_uppercase());
            text.push_str(ch.as_str());
        }
        if let Some(n) = &b.note {
            text.push_str(&format!(". Примітка автора (неперевірена): «{n}»"));
        }
        out.push(RouteAlert {
            km: along / 1000.0,
            off_route_m: off,
            kind: b.kind,
            confidence: s.confidence,
            confirms: s.confirms,
            refutes: s.refutes,
            stop,
            text,
            report_id: s.report.id.clone(),
        });
    }
    out.sort_by(|a, b| a.km.total_cmp(&b.km));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;
    use crate::kinds::ReportKind;
    use crate::report::Visibility;
    use crate::store::tests::draft;

    #[test]
    fn alerts_only_near_route_with_stop_on_low_measure() {
        let me = Identity::from_secret_bytes([1; 32]);
        let mut s = Store::default();
        let now = 1_700_000_000;
        // маршрут уздовж меридіана 30.5 від 50.0 до 50.5
        let poly = vec![
            LatLon::new(50.0, 30.5),
            LatLon::new(50.25, 30.5),
            LatLon::new(50.5, 30.5),
        ];
        let mut net = draft(ReportKind::OverheadNet, Visibility::Private, 50.3);
        net.measures = vec![Measure::HeightCm(410), Measure::WidthCm(800)];
        s.add_own_report(&net, &me, now).unwrap();
        s.add_own_report(
            &draft(ReportKind::Accident, Visibility::Private, 50.1),
            &me,
            now,
        )
        .unwrap();
        let mut far = draft(ReportKind::RoadClosed, Visibility::Private, 50.2);
        far.at = LatLon::new(50.2, 30.6); // ~7 км убік
        s.add_own_report(&far, &me, now).unwrap();

        let o = AlertOptions {
            convoy_height_m: Some(4.3),
            convoy_width_m: Some(3.9),
            ..AlertOptions::default()
        };
        let a = alerts_along(&s, &poly, &o, &me.author(), now + 60);
        assert_eq!(a.len(), 2, "{a:?}");
        assert_eq!(a[0].kind, ReportKind::Accident);
        assert!((a[0].km - 11.1).abs() < 0.3, "{}", a[0].km);
        assert_eq!(a[1].kind, ReportKind::OverheadNet);
        assert!(a[1].stop, "4,10 м < 4,30 + 0,10");
        assert!(a[1].text.contains("СТОП"));
        assert!(a[1].text.contains("ширина проїзду 8.00 м"));
    }

    #[test]
    fn high_enough_is_not_called_safe() {
        let me = Identity::from_secret_bytes([1; 32]);
        let mut s = Store::default();
        let now = 1_700_000_000;
        let mut tr = draft(ReportKind::OverhangingTrees, Visibility::Private, 50.2);
        tr.measures = vec![Measure::HeightCm(520)];
        s.add_own_report(&tr, &me, now).unwrap();
        let poly = vec![LatLon::new(50.0, 30.5), LatLon::new(50.5, 30.5)];
        let o = AlertOptions {
            convoy_height_m: Some(4.3),
            ..AlertOptions::default()
        };
        let a = alerts_along(&s, &poly, &o, &me.author(), now);
        assert_eq!(a.len(), 1);
        assert!(!a[0].stop);
        assert!(a[0].text.to_lowercase().contains("заміряйте"));
        assert!(!a[0].text.contains("безпечно"));
    }
}
