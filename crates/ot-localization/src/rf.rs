//! Орієнтування за «сигналами нагоди»: точки Wi-Fi, вишки мобільного зв'язку, радіостанції.
//!
//! Машина чує передавачі навколо й міряє рівень сигналу (RSSI). Якщо відомо, де стоїть передавач,
//! рівень сигналу дає приблизну відстань до нього (модель втрат на відстані), а кілька відстаней —
//! положення. Точність скромна (десятки–сотні метрів), але вона не залежить від супутників
//! і стримує накопичення похибки одометрії під час РЕБ.
//!
//! Де взяти положення передавачів:
//! * **навчитися самій** ([`RfLearner`]): поки положення надійне (GNSS перевірений, лідар, рельєф),
//!   записувати, де й наскільки сильно чути кожен передавач, і оцінювати його місце;
//! * **база вишок** (наприклад, OpenCellID, ліцензія CC BY-SA 4.0) — [`parse_opencellid_csv`];
//! * вручну (відомі радіостанції, щогли з карти).
//!
//! Під час бойових дій вишки вимикають, переносять або підробляють (фальшиві базові станції),
//! тому положення за радіосигналами проходить ту саму перевірку на узгодженість, що й GNSS,
//! і не вважається незалежним підтвердженням після підміни GNSS.

use serde::Serialize;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum EmitterKind {
    Wifi,
    Cell,
    Broadcast,
}

impl EmitterKind {
    pub fn label(&self) -> &'static str {
        match self {
            EmitterKind::Wifi => "Wi-Fi",
            EmitterKind::Cell => "вишка мобільного зв'язку",
            EmitterKind::Broadcast => "радіостанція",
        }
    }
}

/// Ідентифікатор передавача: BSSID для Wi-Fi, «MCC-MNC-LAC-CID» для вишки, частота для радіо.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct EmitterId {
    pub kind: EmitterKind,
    pub id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum EmitterSource {
    Learned,
    Database,
    Manual,
}

#[derive(Clone, Debug, Serialize)]
pub struct Emitter {
    /// Положення в локальній системі фільтра, м.
    pub x: f64,
    pub y: f64,
    /// Невизначеність положення передавача, м.
    pub pos_sigma_m: f64,
    /// Рівень сигналу на відстані 1 м, дБм (для моделі відстані); `None` — лише «чую, отже поруч».
    pub rssi_1m_dbm: Option<f64>,
    /// Показник втрат (2 — відкритий простір, 3–4 — забудова).
    pub path_loss_exp: f64,
    /// Типовий радіус чутності, м (для передавачів без моделі відстані).
    pub range_m: f64,
    pub source: EmitterSource,
}

#[derive(Clone, Debug, Serialize)]
pub struct RfObservation {
    pub id: EmitterId,
    pub rssi_dbm: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RfFix {
    pub x: f64,
    pub y: f64,
    pub sigma_m: f64,
    pub used: usize,
    /// Скільки передавачів дали відстань (а не лише «чую — отже в радіусі»).
    pub ranged: usize,
}

/// Розкид рівня сигналу через перешкоди (затінення), дБ.
pub const SHADOWING_DB: f64 = 5.0;

impl Emitter {
    /// Відстань за рівнем сигналу і її невизначеність.
    pub fn range_from_rssi(&self, rssi: f64) -> Option<(f64, f64)> {
        let p0 = self.rssi_1m_dbm?;
        let n = self.path_loss_exp.max(1.5);
        let r = 10f64.powf((p0 - rssi) / (10.0 * n)).clamp(1.0, 50_000.0);
        // ±SHADOWING_DB дБ дає множник 10^(σ/10n) — відносна похибка відстані
        let rel = 10f64.powf(SHADOWING_DB / (10.0 * n)) - 1.0;
        Some((r, (r * rel).hypot(self.pos_sigma_m)))
    }
}

/// Карта відомих передавачів.
#[derive(Clone, Debug, Default)]
pub struct RfMap {
    pub emitters: HashMap<EmitterId, Emitter>,
}

impl RfMap {
    pub fn len(&self) -> usize {
        self.emitters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.emitters.is_empty()
    }

    /// Положення за спостереженнями; `guess` — поточна оцінка (з одометрії).
    /// Зважені найменші квадрати по відстанях; передавачі без моделі відстані дають
    /// «зону чутності» (центр передавача з невизначеністю в радіус).
    pub fn locate(&self, obs: &[RfObservation], guess: (f64, f64)) -> Option<RfFix> {
        struct M {
            x: f64,
            y: f64,
            r: f64,
            s: f64,
        }
        let mut ranged: Vec<M> = Vec::new();
        let mut zones: Vec<(f64, f64, f64)> = Vec::new();
        for o in obs {
            let Some(e) = self.emitters.get(&o.id) else {
                continue;
            };
            match e.range_from_rssi(o.rssi_dbm) {
                Some((r, s)) => ranged.push(M {
                    x: e.x,
                    y: e.y,
                    r,
                    s,
                }),
                None => zones.push((e.x, e.y, e.range_m.hypot(e.pos_sigma_m))),
            }
        }
        if ranged.len() + zones.len() == 0 {
            return None;
        }
        if ranged.is_empty() {
            // лише зони чутності (вишки без моделі відстані): найменша зона, без «множення» точності —
            // зони сильно корельовані
            let best = zones.iter().copied().min_by(|a, b| a.2.total_cmp(&b.2))?;
            return Some(RfFix {
                x: best.0,
                y: best.1,
                sigma_m: best.2,
                used: zones.len(),
                ranged: 0,
            });
        }
        if ranged.len() < 3 {
            // одна-дві відстані: «поруч із цими передавачами»; вишки тут лише заважали б
            let w: f64 = ranged.iter().map(|m| 1.0 / (m.r + m.s).powi(2)).sum();
            let x = ranged
                .iter()
                .map(|m| m.x / (m.r + m.s).powi(2))
                .sum::<f64>()
                / w;
            let y = ranged
                .iter()
                .map(|m| m.y / (m.r + m.s).powi(2))
                .sum::<f64>()
                / w;
            let sigma = ranged.iter().map(|m| m.r + m.s).fold(0.0, f64::max);
            return Some(RfFix {
                x,
                y,
                sigma_m: sigma,
                used: ranged.len(),
                ranged: ranged.len(),
            });
        }
        // Гаусс — Ньютон від поточної оцінки
        let (mut x, mut y) = guess;
        for _ in 0..30 {
            let (mut a11, mut a12, mut a22, mut b1, mut b2) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for m in &ranged {
                let (dx, dy) = (x - m.x, y - m.y);
                let d = dx.hypot(dy).max(1.0);
                let (jx, jy) = (dx / d, dy / d);
                let res = m.r - d;
                let w = 1.0 / (m.s * m.s);
                a11 += w * jx * jx;
                a12 += w * jx * jy;
                a22 += w * jy * jy;
                b1 += w * jx * res;
                b2 += w * jy * res;
            }
            let det = a11 * a22 - a12 * a12;
            if det.abs() < 1e-18 {
                return None;
            }
            let sx = (a22 * b1 - a12 * b2) / det;
            let sy = (a11 * b2 - a12 * b1) / det;
            x += sx;
            y += sy;
            if sx.hypot(sy) < 0.1 {
                break;
            }
        }
        // невизначеність: з інформаційної матриці, не менше розкиду залишків
        let (mut a11, mut a22, mut sum_r2) = (0.0, 0.0, 0.0);
        for m in &ranged {
            let (dx, dy) = (x - m.x, y - m.y);
            let d = dx.hypot(dy).max(1.0);
            let w = 1.0 / (m.s * m.s);
            a11 += w * (dx / d).powi(2);
            a22 += w * (dy / d).powi(2);
            sum_r2 += (m.r - d).powi(2);
        }
        let geo = (1.0 / a11.max(1e-12) + 1.0 / a22.max(1e-12)).sqrt();
        let resid = (sum_r2 / ranged.len() as f64).sqrt();
        Some(RfFix {
            x,
            y,
            sigma_m: geo.max(resid).max(5.0),
            used: ranged.len(),
            ranged: ranged.len(),
        })
    }
}

/// Навчання карти передавачів, поки положення машини надійне.
#[derive(Clone, Debug, Default)]
pub struct RfLearner {
    samples: HashMap<EmitterId, Vec<(f64, f64, f64)>>,
    /// Показник втрат для нових передавачів.
    pub path_loss_exp: f64,
}

impl RfLearner {
    pub fn new() -> Self {
        Self {
            samples: HashMap::new(),
            path_loss_exp: 2.7,
        }
    }

    /// Записати, що в точці (x, y) передавач чути з таким рівнем.
    pub fn record(&mut self, x: f64, y: f64, obs: &[RfObservation]) {
        for o in obs {
            let v = self.samples.entry(o.id.clone()).or_default();
            // не більше однієї точки на 10 м шляху
            if v.last().is_none_or(|p| (p.0 - x).hypot(p.1 - y) >= 10.0) {
                v.push((x, y, o.rssi_dbm));
            }
        }
    }

    /// Оцінити положення й потужність передавачів, які чули щонайменше з 6 точок
    /// на відрізку шляху довшому за 150 м. Результат додається в `map` (наявні не перезаписуються).
    pub fn learn_into(&self, map: &mut RfMap) -> usize {
        let mut added = 0;
        let n = self.path_loss_exp;
        for (id, v) in &self.samples {
            if map.emitters.contains_key(id) || v.len() < 6 {
                continue;
            }
            let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for p in v {
                x0 = x0.min(p.0);
                y0 = y0.min(p.1);
                x1 = x1.max(p.0);
                y1 = y1.max(p.1);
            }
            if (x1 - x0).hypot(y1 - y0) < 150.0 {
                continue;
            }
            // старт: зважений за силою сигналу центр; далі перебір по сітці навколо з підбором P0
            let wsum: f64 = v.iter().map(|p| 10f64.powf(p.2 / 20.0)).sum();
            let cx = v.iter().map(|p| p.0 * 10f64.powf(p.2 / 20.0)).sum::<f64>() / wsum;
            let cy = v.iter().map(|p| p.1 * 10f64.powf(p.2 / 20.0)).sum::<f64>() / wsum;
            let cost = |ex: f64, ey: f64| -> (f64, f64) {
                // для заданого місця найкраще P0 — середнє (rssi + 10 n log10 d)
                let ks: Vec<f64> = v
                    .iter()
                    .map(|p| p.2 + 10.0 * n * (p.0 - ex).hypot(p.1 - ey).max(1.0).log10())
                    .collect();
                let p0 = ks.iter().sum::<f64>() / ks.len() as f64;
                let c = ks.iter().map(|k| (k - p0).powi(2)).sum::<f64>();
                (c, p0)
            };
            let mut best = (cx, cy, cost(cx, cy));
            let mut step = 400.0;
            while step >= 5.0 {
                let mut improved = true;
                while improved {
                    improved = false;
                    for (dx, dy) in [(step, 0.0), (-step, 0.0), (0.0, step), (0.0, -step)] {
                        let (ex, ey) = (best.0 + dx, best.1 + dy);
                        let c = cost(ex, ey);
                        if c.0 < best.2 .0 {
                            best = (ex, ey, c);
                            improved = true;
                        }
                    }
                }
                step /= 2.0;
            }
            let resid_db = (best.2 .0 / v.len() as f64).sqrt();
            // з прямої дороги не видно, з якого боку передавач: якщо точки спостереження майже на
            // одній лінії, невизначеність — не менше подвійної відстані від цієї лінії
            let (mx, my) = (
                v.iter().map(|p| p.0).sum::<f64>() / v.len() as f64,
                v.iter().map(|p| p.1).sum::<f64>() / v.len() as f64,
            );
            let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
            for p in v {
                let (dx, dy) = (p.0 - mx, p.1 - my);
                sxx += dx * dx;
                sxy += dx * dy;
                syy += dy * dy;
            }
            let k = v.len() as f64;
            let (sxx, sxy, syy) = (sxx / k, sxy / k, syy / k);
            let disc = ((sxx - syy).powi(2) / 4.0 + sxy * sxy).sqrt();
            let minor = ((sxx + syy) / 2.0 - disc).max(0.0).sqrt();
            let ang = 0.5 * (2.0 * sxy).atan2(sxx - syy);
            let perp = ((best.0 - mx) * -ang.sin() + (best.1 - my) * ang.cos()).abs();
            let ambiguity = if minor < 20.0 { 2.0 * perp } else { 0.0 };
            map.emitters.insert(
                id.clone(),
                Emitter {
                    x: best.0,
                    y: best.1,
                    // що більший розкид рівнів і коротший відрізок спостережень, то менш певне місце
                    pos_sigma_m: (20.0 * resid_db).max(25.0).hypot(ambiguity),
                    rssi_1m_dbm: Some(best.2 .1),
                    path_loss_exp: n,
                    range_m: 300.0,
                    source: EmitterSource::Learned,
                },
            );
            added += 1;
        }
        added
    }
}

/// Рядок бази OpenCellID (CSV: radio,mcc,net,area,cell,unit,lon,lat,range,…) у межах ділянки.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CellRecord {
    pub id: String,
    pub radio: String,
    pub lat: f64,
    pub lon: f64,
    pub range_m: f64,
}

/// Розбір CSV OpenCellID; `keep` вирішує, чи лишати вишку (наприклад, за межами ділянки).
pub fn parse_opencellid_csv(text: &str, keep: impl Fn(f64, f64) -> bool) -> Vec<CellRecord> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            if f.len() < 9 || f[0] == "radio" {
                return None;
            }
            let lon: f64 = f[6].parse().ok()?;
            let lat: f64 = f[7].parse().ok()?;
            if !keep(lat, lon) {
                return None;
            }
            Some(CellRecord {
                id: format!("{}-{}-{}-{}", f[1], f[2], f[3], f[4]),
                radio: f[0].to_string(),
                lat,
                lon,
                range_m: f[8].parse::<f64>().unwrap_or(1000.0).clamp(100.0, 35_000.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rssi(p0: f64, n: f64, d: f64) -> f64 {
        p0 - 10.0 * n * d.max(1.0).log10()
    }

    fn wifi(i: usize) -> EmitterId {
        EmitterId {
            kind: EmitterKind::Wifi,
            id: format!("ap{i}"),
        }
    }

    #[test]
    fn trilateration_from_known_emitters() {
        let aps = [(0.0, 0.0), (200.0, 0.0), (0.0, 200.0), (200.0, 200.0)];
        let mut map = RfMap::default();
        for (i, a) in aps.iter().enumerate() {
            map.emitters.insert(
                wifi(i),
                Emitter {
                    x: a.0,
                    y: a.1,
                    pos_sigma_m: 5.0,
                    rssi_1m_dbm: Some(-40.0),
                    path_loss_exp: 2.7,
                    range_m: 150.0,
                    source: EmitterSource::Manual,
                },
            );
        }
        let truth = (70.0, 120.0);
        let obs: Vec<RfObservation> = aps
            .iter()
            .enumerate()
            .map(|(i, a)| RfObservation {
                id: wifi(i),
                rssi_dbm: rssi(-40.0, 2.7, (a.0 - truth.0).hypot(a.1 - truth.1)),
            })
            .collect();
        let f = map.locate(&obs, (100.0, 100.0)).unwrap();
        assert!((f.x - truth.0).hypot(f.y - truth.1) < 5.0, "{f:?}");
        assert_eq!(f.used, 4);
        // невідомий передавач ігнорується, а одна вишка без моделі дає зону чутності
        let cell = EmitterId {
            kind: EmitterKind::Cell,
            id: "255-1-100-7".into(),
        };
        map.emitters.insert(
            cell.clone(),
            Emitter {
                x: 1000.0,
                y: 0.0,
                pos_sigma_m: 50.0,
                rssi_1m_dbm: None,
                path_loss_exp: 3.0,
                range_m: 2000.0,
                source: EmitterSource::Database,
            },
        );
        let z = map
            .locate(
                &[RfObservation {
                    id: cell,
                    rssi_dbm: -80.0,
                }],
                (0.0, 0.0),
            )
            .unwrap();
        assert!(z.sigma_m >= 1000.0 && (z.x - 1000.0).abs() < 1.0, "{z:?}");
    }

    #[test]
    fn learns_emitter_position_while_driving() {
        let ap = (300.0, 40.0);
        let mut l = RfLearner::new();
        for k in 0..60 {
            let x = k as f64 * 10.0;
            let noise = ((k * 37 % 11) as f64 - 5.0) * 0.6;
            l.record(
                x,
                0.0,
                &[RfObservation {
                    id: wifi(1),
                    rssi_dbm: rssi(-38.0, 2.7, (x - ap.0).hypot(ap.1)) + noise,
                }],
            );
        }
        let mut map = RfMap::default();
        assert_eq!(l.learn_into(&mut map), 1);
        let e = &map.emitters[&wifi(1)];
        // з прямої дороги поперечна сторона неоднозначна: перевіряємо відстань від дороги й місце вздовж
        assert!((e.x - ap.0).abs() < 40.0, "{e:?}");
        assert!((e.y.abs() - ap.1).abs() < 40.0, "{e:?}");
    }

    #[test]
    fn opencellid_csv() {
        let t = "radio,mcc,net,area,cell,unit,lon,lat,range,samples,changeable,created,updated,averageSignal\n\
                 LTE,255,1,12345,678901,0,30.5234,50.4501,1500,10,1,0,0,0\n\
                 GSM,255,3,1,2,0,24.0,49.8,800,3,1,0,0,0\n";
        let v = parse_opencellid_csv(t, |la, lo| la > 50.0 && lo > 30.0);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].id, "255-1-12345-678901");
        assert_eq!(v[0].range_m, 1500.0);
    }

    #[test]
    fn fake_tower_fix_rejected_by_localizer() {
        use crate::ekf::Pose2;
        use crate::localizer::Localizer;
        let mut loc = Localizer::new(Pose2::new(0.0, 0.0, 0.0), None);
        let fake = RfFix {
            x: 2_000.0,
            y: 0.0,
            sigma_m: 30.0,
            used: 3,
            ranged: 3,
        };
        assert!(!loc.radio_fix(&fake));
        assert!(loc.events.iter().any(|e| e.contains("радіосигналами")));
        let ok = RfFix {
            x: 3.0,
            y: -2.0,
            sigma_m: 30.0,
            used: 3,
            ranged: 3,
        };
        assert!(loc.radio_fix(&ok));
    }
}
