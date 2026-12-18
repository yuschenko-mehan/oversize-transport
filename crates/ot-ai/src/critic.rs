//! Критик: звіряє карту з лідаром і Зором. Будь-яка розбіжність — привід зупинитися й перевірити.

use crate::zir::SceneObservation;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Verdict {
    /// Збігається.
    Ok,
    /// Карта неточна — оновити, але рух можливий.
    MapMismatch,
    /// Перевірити вручну перед рухом.
    CheckManually,
    /// Зупинитися: проїзд неможливий або небезпечний.
    Stop,
}

#[derive(Clone, Debug, Serialize)]
pub struct Discrepancy {
    pub verdict: Verdict,
    pub what: String,
    pub map_says: String,
    pub sensors_say: String,
    pub action: String,
}

/// Що карта очікує в цьому місці.
#[derive(Clone, Debug, Default, Serialize)]
pub struct MapExpectation {
    pub road: bool,
    pub forest: bool,
    pub bridge: bool,
    pub power_line: bool,
    pub embankment: bool,
    /// Габарит по висоті з карти (міст, шляхопровід, ЛЕП).
    pub max_height_m: Option<f64>,
}

/// Що реально виміряли датчики.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SensorEvidence {
    /// Найменша висота над дорогою з лідара (м).
    pub lidar_overhead_m: Option<f64>,
    pub lidar_embankment: bool,
    pub lidar_forest: bool,
    pub vision: Option<SceneObservation>,
}

/// Перевірка проїзду під спорудою: лідар проти карти. Саме це правило автор попросив вбудувати:
/// перед проїздом під мостом чи дротами Зір перевіряє реальну висоту і порівнює з картою.
pub fn check_clearance(
    map_height_m: Option<f64>,
    lidar_overhead_m: Option<f64>,
    sign_m: Option<f64>,
    convoy_height_m: f64,
    margin_m: f64,
) -> Discrepancy {
    let need = convoy_height_m + margin_m;
    let fmt = |v: Option<f64>| {
        v.map(|h| format!("{h:.2} м"))
            .unwrap_or_else(|| "немає даних".into())
    };
    let map_s = fmt(map_height_m);
    let mut sensors = format!("лідар: {}", fmt(lidar_overhead_m));
    if let Some(s) = sign_m {
        sensors.push_str(&format!(", знак: {s:.2} м"));
    }
    // найменше з усіх відомих значень — найобережніше
    let known: Vec<f64> = [map_height_m, lidar_overhead_m, sign_m]
        .into_iter()
        .flatten()
        .collect();
    let worst = known.iter().cloned().fold(f64::INFINITY, f64::min);
    if let Some(l) = lidar_overhead_m {
        if l < need {
            return Discrepancy {
                verdict: Verdict::Stop,
                what: "проїзд під спорудою".into(),
                map_says: map_s,
                sensors_say: sensors,
                action: format!("СТОП: виміряно {l:.2} м, потрібно {need:.2} м. Шукати об'їзд або погодити підняття дротів"),
            };
        }
        if let Some(m) = map_height_m {
            if l + 0.1 < m {
                return Discrepancy {
                    verdict: Verdict::MapMismatch,
                    what: "висота споруди на карті завищена".into(),
                    map_says: map_s,
                    sensors_say: sensors,
                    action: format!(
                        "Проїзд можливий (запас {:.2} м), але оновіть карту значенням {l:.2} м",
                        l - need
                    ),
                };
            }
        }
        if worst < need {
            return Discrepancy {
                verdict: Verdict::CheckManually,
                what: "знак або карта показують меншу висоту, ніж лідар".into(),
                map_says: map_s,
                sensors_say: sensors,
                action:
                    "Зупинитися перед спорудою й виміряти висоту вручну (рейкою чи далекоміром)"
                        .into(),
            };
        }
        return Discrepancy {
            verdict: Verdict::Ok,
            what: "проїзд під спорудою".into(),
            map_says: map_s,
            sensors_say: sensors,
            action: format!("Запас по висоті {:.2} м", l - need),
        };
    }
    // лідар ще не бачить споруду
    let verdict = if worst < need {
        Verdict::Stop
    } else {
        Verdict::CheckManually
    };
    Discrepancy {
        verdict,
        what: "проїзд під спорудою без вимірювання лідаром".into(),
        map_says: map_s,
        sensors_say: sensors,
        action: if verdict == Verdict::Stop {
            format!("СТОП: за відомими даними {worst:.2} м < потрібних {need:.2} м")
        } else {
            "Знизити швидкість і зупинитися перед спорудою, поки лідар не виміряє висоту".into()
        },
    }
}

/// Загальна звірка карти з датчиками в поточному місці.
pub fn cross_check(
    map: &MapExpectation,
    ev: &SensorEvidence,
    convoy_height_m: f64,
    margin_m: f64,
) -> Vec<Discrepancy> {
    let mut out = Vec::new();
    let v = ev.vision.clone().unwrap_or_default();
    let structure_expected = map.bridge || map.power_line || map.max_height_m.is_some();
    let structure_seen = v.bridge_or_overpass == Some(true)
        || v.power_lines == Some(true)
        || ev.lidar_overhead_m.is_some_and(|h| h < 12.0);
    if structure_expected || structure_seen {
        out.push(check_clearance(
            map.max_height_m,
            ev.lidar_overhead_m,
            v.height_sign_m,
            convoy_height_m,
            margin_m,
        ));
    }
    if structure_seen && !structure_expected {
        out.push(Discrepancy {
            verdict: Verdict::MapMismatch,
            what: "споруда над дорогою, якої немає на карті".into(),
            map_says: "немає".into(),
            sensors_say: format!("лідар/камера бачать споруду ({})", v.source),
            action: "Додати споруду в карту; маршрут перерахувати з виміряною висотою".into(),
        });
    }
    if map.road && v.road_visible == Some(false) {
        out.push(Discrepancy {
            verdict: Verdict::CheckManually,
            what: "дороги не видно там, де вона є на карті".into(),
            map_says: "дорога".into(),
            sensors_say: format!("камера: дороги не видно ({})", v.source),
            action:
                "Зупинитися: дорогу могло бути зруйновано чи перекрито; не з'їжджати з покриття"
                    .into(),
        });
    }
    let emb_seen = ev.lidar_embankment || v.embankment == Some(true) || v.trench == Some(true);
    if emb_seen && !map.embankment {
        out.push(Discrepancy {
            verdict: Verdict::CheckManually,
            what: "насип, вал чи окоп, яких немає на карті".into(),
            map_says: "немає".into(),
            sensors_say: "лідар/камера бачать земляні споруди".into(),
            action: "Не заїжджати й не наближатися: можливе мінування. Повідомити ДСНС, позначити на карті".into(),
        });
    }
    let forest_seen = ev.lidar_forest || v.forest == Some(true);
    if forest_seen != map.forest && (ev.lidar_forest || v.forest.is_some()) {
        out.push(Discrepancy {
            verdict: Verdict::MapMismatch,
            what: if forest_seen {
                "ліс, якого немає на карті".into()
            } else {
                "на карті ліс, а датчики його не бачать".into()
            },
            map_says: if map.forest {
                "ліс".into()
            } else {
                "немає лісу".into()
            },
            sensors_say: if forest_seen {
                "ліс".into()
            } else {
                "відкрита місцевість".into()
            },
            action: "Оновити шар лісів у карті".into(),
        });
    }
    if v.obstacle_on_road == Some(true) {
        out.push(Discrepancy {
            verdict: Verdict::Stop,
            what: "перешкода на дорозі".into(),
            map_says: "вільна дорога".into(),
            sensors_say: format!("камера: перешкода ({})", v.source),
            action: "Зупинитися й оглянути; підозрілі предмети не чіпати, викликати 101/102".into(),
        });
    }
    out.sort_by_key(|d| std::cmp::Reverse(d.verdict));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearance_rules() {
        // карта 4.7, лідар 4.4, поїзд 4.3 + 0.1 → проїзд можливий, але карта завищена
        let d = check_clearance(Some(4.7), Some(4.45), None, 4.3, 0.1);
        assert_eq!(d.verdict, Verdict::MapMismatch);
        // лідар менше потрібного → стоп
        assert_eq!(
            check_clearance(Some(4.7), Some(4.35), None, 4.3, 0.1).verdict,
            Verdict::Stop
        );
        // лідар ще не бачить, карта достатня → зупинитися перед спорудою й виміряти
        assert_eq!(
            check_clearance(Some(5.0), None, None, 4.3, 0.1).verdict,
            Verdict::CheckManually
        );
        // знак показує менше, ніж лідар → перевірити вручну
        assert_eq!(
            check_clearance(None, Some(4.6), Some(4.2), 4.3, 0.1).verdict,
            Verdict::CheckManually
        );
        assert_eq!(
            check_clearance(Some(5.0), Some(5.0), None, 4.3, 0.1).verdict,
            Verdict::Ok
        );
    }

    #[test]
    fn unmapped_structure_and_berm() {
        let map = MapExpectation {
            road: true,
            ..Default::default()
        };
        let ev = SensorEvidence {
            lidar_overhead_m: Some(4.4),
            lidar_embankment: true,
            vision: Some(SceneObservation {
                road_visible: Some(true),
                power_lines: Some(true),
                source: "тест".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d = cross_check(&map, &ev, 4.5, 0.1);
        assert_eq!(d[0].verdict, Verdict::Stop);
        assert!(d
            .iter()
            .any(|x| x.what.contains("немає на карті") && x.what.contains("споруда")));
        assert!(d.iter().any(|x| x.action.contains("мінування")));
    }
}
