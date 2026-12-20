//! Перешкоди над шляхом на всіх ділянках (дорога, залізниця, вода): що з кожною робити.

use crate::rules::OverheadRules;
use ot_core::LatLon;
use ot_maps::{Mode, OverheadItem, OverheadKind};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum OverheadStatus {
    /// Висота відома й достатня (перед проїздом усе одно замір лідаром).
    Clear,
    /// Висота невідома — замір і запит власнику.
    Measure,
    /// Дроти нижчі за потрібне — тимчасове підняття чи відключення власником.
    Lift,
    /// Не пройти (міст, споруда, сітка, гілки або підняття дротів не дозволене в налаштуваннях).
    Blocked,
}

impl OverheadStatus {
    pub fn label_uk(&self) -> &'static str {
        match self {
            OverheadStatus::Clear => "висоти достатньо",
            OverheadStatus::Measure => "висота невідома — заміряти й запитати власника",
            OverheadStatus::Lift => "підняти або відключити дроти (власник лінії)",
            OverheadStatus::Blocked => "не пройти",
        }
    }
}

/// Що дозволено планувати як окремий крок погодження.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct OverheadAllowances {
    /// Планувати проїзд під дротами, нижчими за потрібне, з тимчасовим підняттям чи відключенням власником.
    pub power_line_lift: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct OverheadCheck {
    pub mode: Mode,
    pub kind: OverheadKind,
    pub at: LatLon,
    /// Назва дороги, лінії чи водного шляху.
    pub place: String,
    pub height_m: Option<f64>,
    /// Потрібна висота (з запасом) над поверхнею дороги / головкою рейки / рівнем води.
    pub need_m: f64,
    pub voltage_kv: Option<f64>,
    pub status: OverheadStatus,
    /// Довідка: найменша проєктна висота проводу над дорогою за нормами (лише для доріг).
    pub reference_min_m: Option<f64>,
    pub note: String,
}

pub fn classify(
    kind: OverheadKind,
    height: Option<f64>,
    need: f64,
    a: &OverheadAllowances,
) -> OverheadStatus {
    let Some(h) = height else {
        return OverheadStatus::Measure;
    };
    if h >= need {
        return OverheadStatus::Clear;
    }
    if kind.is_wire() && a.power_line_lift {
        OverheadStatus::Lift
    } else {
        OverheadStatus::Blocked
    }
}

pub fn check_item(
    mode: Mode,
    place: &str,
    item: &OverheadItem,
    need: f64,
    a: &OverheadAllowances,
    rules: &OverheadRules,
) -> OverheadCheck {
    let status = classify(item.kind, item.height_m, need, a);
    let reference = if mode == Mode::Road && item.kind == OverheadKind::PowerLine {
        item.voltage_kv.and_then(|kv| rules.road_min_for(kv))
    } else {
        None
    };
    let mut note = match (status, mode) {
        (OverheadStatus::Measure, Mode::Rail) => {
            "висоту над колією знає власник лінії чи залізниця — запитати; при огляді колії — заміряти".into()
        }
        (OverheadStatus::Measure, Mode::Water) => {
            "висоту над розрахунковим рівнем води уточнити в адміністрації водного шляху; рівень води змінюється".into()
        }
        (OverheadStatus::Measure, _) => match item.kind {
            OverheadKind::AntiDroneNet => {
                "перед сіткою зупинитися й заміряти лідаром; якщо нижча — СТОП, підняти можна лише з дозволу власника дороги й тих, хто її встановив".into()
            }
            OverheadKind::TreeCanopy => {
                "заміряти лідаром; якщо гілки нижчі — погодити обрізку з балансоутримувачем дороги".into()
            }
            _ => "перед проїздом зупинитися й заміряти лідаром; СТОП, якщо менше потрібного".into(),
        },
        (OverheadStatus::Clear, Mode::Road) if item.kind == OverheadKind::AntiDroneNet => {
            "висоти досі вистачало, але сітка провисає — звірити лідаром; самостійно не знімати".into()
        }
        (OverheadStatus::Clear, Mode::Road) => "перед проїздом звірити замір лідаром із картою".into(),
        (OverheadStatus::Lift, _) => {
            "окремий крок у плані дозволів: власник лінії піднімає чи відключає дроти на час проїзду".into()
        }
        (OverheadStatus::Blocked, _) => "нижче за потрібну висоту — цим шляхом не їхати".into(),
        _ => String::new(),
    };
    if let Some(r) = reference {
        note.push_str(&format!(
            "; проєктна найменша висота для {:.0} кВ за ПУЕ — {r:.1} м (довідка, провис буває нижчим)",
            item.voltage_kv.unwrap_or(0.0)
        ));
    }
    OverheadCheck {
        mode,
        kind: item.kind,
        at: item.at,
        place: place.to_string(),
        height_m: item.height_m,
        need_m: need,
        voltage_kv: item.voltage_kv,
        status,
        reference_min_m: reference,
        note,
    }
}

/// Вид нависання над дорогою за назвою з позначки чи імпорту OSM.
fn road_overhead_kind(label: &str) -> OverheadKind {
    let l = label.to_lowercase();
    if l.contains("сітк") || l.contains("net") || l.contains("реб") {
        OverheadKind::AntiDroneNet
    } else if l.contains("крон") || l.contains("дерев") || l.contains("гілк") {
        OverheadKind::TreeCanopy
    } else {
        OverheadKind::Other
    }
}

/// Перешкоди над дорожнім маршрутом: дроти, сітки й крони з позначок, споруди з невідомою висотою,
/// а також крони з супутникових даних (з переліку споруд маршруту).
pub fn road_checks(
    route: &ot_routing::RoutePlan,
    roads: &ot_maps::RoadNetwork,
    need: f64,
    a: &OverheadAllowances,
    rules: &OverheadRules,
) -> Vec<OverheadCheck> {
    let mut out: Vec<OverheadCheck> = Vec::new();
    let mut push = |c: OverheadCheck| {
        if !out
            .iter()
            .any(|x| x.kind == c.kind && x.at.haversine_m(&c.at) < 30.0)
        {
            out.push(c);
        }
    };
    for &ei in &route.edges {
        let Some(e) = roads.edges.get(ei) else {
            continue;
        };
        let at = e.attrs.clone();
        let g = &e.geometry;
        let mid = if g.len() == 2 {
            LatLon::new((g[0].lat + g[1].lat) / 2.0, (g[0].lon + g[1].lon) / 2.0)
        } else {
            g[g.len() / 2]
        };
        let item = |kind, height_m| OverheadItem {
            kind,
            at: mid,
            height_m,
            voltage_kv: None,
            name: None,
            source: None,
        };
        if at.power_line_crossing || at.power_line_height_m.is_some() {
            push(check_item(
                Mode::Road,
                &at.name,
                &item(OverheadKind::PowerLine, at.power_line_height_m),
                need,
                a,
                rules,
            ));
        }
        if let Some(label) = &at.overhead {
            push(check_item(
                Mode::Road,
                &at.name,
                &item(road_overhead_kind(label), at.max_height_m),
                need,
                a,
                rules,
            ));
        } else if at.max_height_m.is_none() && (at.under_structure || at.tunnel) {
            push(check_item(
                Mode::Road,
                &at.name,
                &item(OverheadKind::Bridge, None),
                need,
                a,
                rules,
            ));
        }
    }
    for s in &route.structures {
        if s.kind == ot_maps::roads::CANOPY {
            push(check_item(
                Mode::Road,
                &s.road,
                &OverheadItem {
                    kind: OverheadKind::TreeCanopy,
                    at: s.location,
                    height_m: None,
                    voltage_kv: None,
                    name: None,
                    source: Some("супутникові дані".into()),
                },
                need,
                a,
                rules,
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        let none = OverheadAllowances::default();
        let all = OverheadAllowances {
            power_line_lift: true,
        };
        use OverheadKind::*;
        assert_eq!(
            classify(PowerLine, None, 4.4, &none),
            OverheadStatus::Measure
        );
        assert_eq!(
            classify(PowerLine, Some(5.0), 4.4, &none),
            OverheadStatus::Clear
        );
        assert_eq!(
            classify(PowerLine, Some(4.0), 4.4, &none),
            OverheadStatus::Blocked
        );
        assert_eq!(
            classify(PowerLine, Some(4.0), 4.4, &all),
            OverheadStatus::Lift
        );
        assert_eq!(
            classify(AntiDroneNet, Some(4.0), 4.4, &all),
            OverheadStatus::Blocked
        );
        assert_eq!(
            classify(TreeCanopy, Some(4.0), 4.4, &all),
            OverheadStatus::Blocked
        );
        assert_eq!(
            classify(Bridge, Some(4.0), 4.4, &all),
            OverheadStatus::Blocked
        );
        let rules = crate::rules::ModeRules::builtin("UA").unwrap().overhead;
        let c = check_item(
            Mode::Road,
            "дорога",
            &OverheadItem {
                kind: PowerLine,
                at: LatLon::new(50.0, 30.0),
                height_m: None,
                voltage_kv: Some(330.0),
                name: None,
                source: None,
            },
            4.4,
            &none,
            &rules,
        );
        assert_eq!(c.reference_min_m, Some(8.5));
        assert!(c.note.contains("ПУЕ"));
    }
}
