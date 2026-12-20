//! Поїздка вздовж справжнього маршруту з карти: орієнтири для лідара з OpenStreetMap, рельєф
//! з Copernicus DEM. Датчики (одометрія, лідар, барометр, GNSS з підміною й глушінням) —
//! симульовані, а карта, з якою їх звіряють, — справжня.

use crate::ekf::{Ekf, Pose2};
use crate::gnss::{GnssFix, GnssTrust};
use crate::icp::Icp2d;
use crate::localizer::{Localizer, PositionSource};
use crate::sim::Rng;
use crate::terrain::{HeightMap, TerrainMatcher};
use crate::wrap_angle;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct RouteSimOptions {
    pub speed_mps: f64,
    pub dt: f64,
    /// Скільки метрів маршруту проїхати (довгі маршрути обрізаються).
    pub max_length_m: f64,
    pub lidar_range_m: f64,
    /// Чи підміняти й глушити GNSS (частини поїздки 30–60 % і 70–80 %).
    pub attack_gnss: bool,
    /// Як часто пробувати звірку з рельєфом і на якій довжині профілю.
    pub terrain_every_m: f64,
    pub terrain_window_m: f64,
    /// Кілька супутникових систем (GPS, ГЛОНАСС, Galileo, BeiDou) замість одного спільного рішення.
    pub multi_gnss: bool,
    /// Підміняти всі системи узгоджено (складна атака); інакше лише GPS (найчастіший випадок).
    pub spoof_all_systems: bool,
    /// Радіосигнали нагоди: точки Wi-Fi уздовж дороги (місця вивчаються під час руху, поки положення
    /// надійне) і вишки мобільного зв'язку з бази (лише «чую — отже в радіусі»).
    pub radio: bool,
    /// Зміщення гіроскопа, рад/с (2e-5 ≈ 4°/год — звичайний автомобільний MEMS після калібрування).
    pub gyro_bias_rad_s: f64,
    pub seed: u64,
}

impl Default for RouteSimOptions {
    fn default() -> Self {
        Self {
            speed_mps: 12.0,
            dt: 0.1,
            max_length_m: 15_000.0,
            lidar_range_m: 40.0,
            attack_gnss: true,
            terrain_every_m: 500.0,
            terrain_window_m: 2_000.0,
            gyro_bias_rad_s: 2e-5,
            multi_gnss: false,
            radio: false,
            spoof_all_systems: false,
            seed: 7,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RouteSimResult {
    pub length_m: f64,
    pub duration_s: f64,
    pub landmarks_near_route: usize,
    pub lidar_fixes: usize,
    pub terrain_fixes: usize,
    /// Спроби звірки з рельєфом, відкинуті як неоднозначні (рівнина) чи неточні.
    pub terrain_rejected: usize,
    pub final_error_fused_m: f64,
    pub final_error_odometry_only_m: f64,
    pub max_error_fused_m: f64,
    pub mean_error_fused_m: f64,
    pub gnss_trusted: usize,
    pub gnss_rejected_or_spoofed: usize,
    pub gnss_jammed: usize,
    pub spoofed_fixes_accepted: usize,
    /// Скільки разів окрему систему відкинуто, бо вона розійшлася з іншими.
    pub constellation_outliers: usize,
    /// Радіо: вивчено передавачів, прийнято й відкинуто поправок.
    pub radio_emitters_learned: usize,
    pub radio_fixes: usize,
    pub radio_rejected: usize,
    pub events: Vec<String>,
}

/// Справжні положення через кожні `step` метрів уздовж ламаної.
fn resample(path: &[(f64, f64)], step: f64, max_len: f64) -> Vec<(f64, f64)> {
    let mut out = vec![path[0]];
    let mut carry = 0.0;
    let mut total = 0.0;
    for w in path.windows(2) {
        let (a, b) = (w[0], w[1]);
        let d = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        if d < 1e-9 {
            continue;
        }
        let mut s = step - carry;
        while s <= d {
            let t = s / d;
            out.push((a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)));
            total += step;
            if total >= max_len {
                return out;
            }
            s += step;
        }
        carry = d - (s - step);
    }
    out
}

/// Симуляція поїздки. `path` і `landmarks` — у локальній системі (м), `heights` — рельєф у тій самій системі.
pub fn simulate_route(
    path: &[(f64, f64)],
    landmarks: &[(f64, f64)],
    heights: Option<&dyn HeightMap>,
    o: &RouteSimOptions,
) -> Option<RouteSimResult> {
    if path.len() < 2 {
        return None;
    }
    let step = o.speed_mps * o.dt;
    // щільна лінія маршруту (кожні 2 м) і рух по ній «чистим переслідуванням» (pure pursuit):
    // справжня траєкторія кінематично узгоджена з тим, що бачать колеса й гіроскоп
    let pts = resample(path, 2.0, o.max_length_m + 100.0);
    if pts.len() < 20 {
        return None;
    }
    let lookahead_m = 15.0;
    let ahead = (lookahead_m / 2.0) as usize;
    let d2 = |a: (f64, f64), p: &Pose2| (a.0 - p.x).powi(2) + (a.1 - p.y).powi(2);
    let first = pts[ahead.min(pts.len() - 1)];
    let mut pose = Pose2::new(
        pts[0].0,
        pts[0].1,
        (first.1 - pts[0].1).atan2(first.0 - pts[0].0),
    );
    let mut truth = vec![pose];
    let mut controls: Vec<(f64, f64)> = Vec::new();
    let mut idx = 0usize;
    let last_pt = *pts.last().expect("непорожньо");
    let mut travelled = 0.0;
    while travelled < o.max_length_m {
        // найближча точка лінії попереду (у вікні 60 м — щоб не перескочити на зустрічний бік розвороту)
        let end = (idx + 30).min(pts.len() - 1);
        if let Some(j) =
            (idx..=end).min_by(|&a, &b| d2(pts[a], &pose).total_cmp(&d2(pts[b], &pose)))
        {
            idx = j;
        }
        if (idx + ahead >= pts.len() && d2(last_pt, &pose) < 25.0) || idx + 1 >= pts.len() {
            break;
        }
        let target = pts[(idx + ahead).min(pts.len() - 1)];
        let alpha = wrap_angle((target.1 - pose.y).atan2(target.0 - pose.x) - pose.theta);
        // ціль позаду (розворот) — повертаємо з найбільшою кутовою швидкістю
        let w = if alpha.abs() > std::f64::consts::FRAC_PI_2 {
            0.5 * alpha.signum()
        } else {
            (2.0 * o.speed_mps * alpha.sin() / lookahead_m).clamp(-0.5, 0.5)
        };
        let v = o.speed_mps;
        pose.x += v * o.dt * (pose.theta + w * o.dt / 2.0).cos();
        pose.y += v * o.dt * (pose.theta + w * o.dt / 2.0).sin();
        pose.theta = wrap_angle(pose.theta + w * o.dt);
        truth.push(pose);
        controls.push((v, w));
        travelled += v * o.dt;
    }
    if truth.len() < 20 {
        return None;
    }
    let pts: Vec<(f64, f64)> = truth.iter().map(|p| (p.x, p.y)).collect();
    // орієнтири лише поблизу маршруту
    let near: Vec<(f64, f64)> = landmarks
        .iter()
        .copied()
        .filter(|l| {
            pts.iter().step_by(10).any(|p| {
                (p.0 - l.0).powi(2) + (p.1 - l.1).powi(2) < (o.lidar_range_m + 20.0).powi(2)
            })
        })
        .collect();
    let mut r = Rng(o.seed.max(1));
    let icp = (near.len() >= 3).then(|| Icp2d::new(near.clone()));
    let mut loc = Localizer::new(truth[0], icp);
    let mut dead = Ekf::new(truth[0], 2.0, 0.02);
    let n = truth.len();
    let duration = n as f64 * o.dt;
    let (mut trusted, mut rejected, mut jammed, mut spoof_ok) = (0, 0, 0, 0);
    let mut outlier_checks = 0usize;
    // радіопередавачі: Wi-Fi кожні ~60–110 м обабіч дороги, вишки кожні ~3 км за 300–800 м
    use crate::rf::{
        Emitter, EmitterId, EmitterKind, EmitterSource, RfLearner, RfMap, RfObservation,
    };
    struct Tx {
        id: EmitterId,
        x: f64,
        y: f64,
        p0: f64,
        n: f64,
        range: f64,
    }
    let mut txs: Vec<Tx> = Vec::new();
    let mut rf_map = RfMap::default();
    // окремий генератор, щоб увімкнене радіо не змінювало шум решти датчиків (чесне порівняння)
    let mut rr = Rng(o.seed.wrapping_mul(7_919).max(1));
    if o.radio {
        let mut acc = 0.0;
        let mut next_wifi = 0.0;
        let mut next_cell = 500.0;
        for (i, w) in truth.windows(2).enumerate() {
            acc += w[0].dist(&w[1]);
            let (nx, ny) = (-w[1].theta.sin(), w[1].theta.cos());
            // та сама дорога вдруге (туди й назад) — ті самі точки Wi-Fi, нових не ставимо
            let near_known = txs.iter().any(|t| {
                t.id.kind == EmitterKind::Wifi && (t.x - w[1].x).hypot(t.y - w[1].y) < 60.0
            });
            if acc >= next_wifi && !near_known {
                let side = if i % 2 == 0 { 1.0 } else { -1.0 } * (15.0 + 25.0 * rr.f());
                txs.push(Tx {
                    id: EmitterId {
                        kind: EmitterKind::Wifi,
                        id: format!("wifi-{}", txs.len()),
                    },
                    x: w[1].x + nx * side,
                    y: w[1].y + ny * side,
                    p0: -38.0 + rr.g(3.0),
                    n: 2.7,
                    range: 120.0,
                });
                next_wifi = acc + 60.0 + 50.0 * rr.f();
            }
            if acc >= next_cell {
                let side = if i % 2 == 0 { 1.0 } else { -1.0 } * (300.0 + 500.0 * rr.f());
                let (cx, cy) = (w[1].x + nx * side, w[1].y + ny * side);
                let id = EmitterId {
                    kind: EmitterKind::Cell,
                    id: format!("255-1-1-{}", txs.len()),
                };
                // з бази відоме лише місце (з похибкою) і радіус
                rf_map.emitters.insert(
                    id.clone(),
                    Emitter {
                        x: cx + rr.g(80.0),
                        y: cy + rr.g(80.0),
                        pos_sigma_m: 120.0,
                        rssi_1m_dbm: None,
                        path_loss_exp: 3.0,
                        range_m: 2_500.0,
                        source: EmitterSource::Database,
                    },
                );
                txs.push(Tx {
                    id,
                    x: cx,
                    y: cy,
                    p0: -20.0,
                    n: 3.0,
                    range: 2_500.0,
                });
                next_cell = acc + 3_000.0;
            }
        }
    }
    let mut learner = RfLearner::new();
    let (mut radio_fixes, mut radio_rejected) = (0usize, 0usize);
    let mut since_learn = 0.0;
    let (mut lidar_fixes, mut terrain_fixes, mut terrain_rejected) = (0, 0, 0);
    let mut max_err = 0.0f64;
    let mut sum_err = 0.0;
    let baro_bias = 37.0; // барометр не знає абсолютної висоти — звірка за формою профілю
    let mut profile: Vec<((f64, f64), f64)> = Vec::new();
    let mut since_profile = 0.0;
    let mut since_terrain = 0.0;
    let matcher = TerrainMatcher {
        search_radius_m: 200.0,
        step_m: 10.0,
    };
    for k in 1..n {
        let t = k as f64 * o.dt;
        let p1 = truth[k];
        let (v, w) = controls[k - 1];
        // одометрія: похибка масштабу 1,5 % і зміщення гіроскопа
        let vm = v * 1.015 + r.g(0.05);
        let wm = w + o.gyro_bias_rad_s + r.g(0.001);
        loc.odometry(vm, wm, o.dt);
        dead.predict(vm, wm, o.dt);
        if k % 10 == 0 {
            let frac = t / duration;
            let spoof = o.attack_gnss && (0.3..0.6).contains(&frac);
            let jam = o.attack_gnss && (0.7..0.8).contains(&frac);
            let fix = if jam {
                GnssFix {
                    t,
                    x: p1.x + r.g(30.0),
                    y: p1.y + r.g(30.0),
                    hdop: 15.0,
                    satellites: 3,
                }
            } else if spoof {
                let off = ((frac - 0.3) * duration * 15.0).min(500.0);
                GnssFix {
                    t,
                    x: p1.x + off,
                    y: p1.y + off * 0.5,
                    hdop: 0.9,
                    satellites: 12,
                }
            } else {
                GnssFix {
                    t,
                    x: p1.x + r.g(2.0),
                    y: p1.y + r.g(2.0),
                    hdop: 0.9,
                    satellites: 12,
                }
            };
            if o.multi_gnss {
                use crate::gnss::{Constellation, ConstellationFix};
                let systems = [
                    Constellation::Gps,
                    Constellation::Glonass,
                    Constellation::Galileo,
                    Constellation::Beidou,
                ];
                let fixes: Vec<ConstellationFix> = systems
                    .iter()
                    .map(|&sys| {
                        let spoofed = spoof && (sys == Constellation::Gps || o.spoof_all_systems);
                        let f = if jam {
                            GnssFix {
                                satellites: 2,
                                hdop: 15.0,
                                ..fix
                            }
                        } else if spoofed {
                            fix
                        } else {
                            GnssFix {
                                t,
                                x: p1.x + r.g(2.5),
                                y: p1.y + r.g(2.5),
                                hdop: 1.2,
                                satellites: 7,
                            }
                        };
                        ConstellationFix {
                            system: sys,
                            fix: f,
                        }
                    })
                    .collect();
                let m = loc.gnss_multi(&fixes);
                match m.trust {
                    GnssTrust::Trusted => {
                        trusted += 1;
                        if m.accepted.is_some_and(|a| {
                            ((a.x - p1.x).powi(2) + (a.y - p1.y).powi(2)).sqrt() > 30.0
                        }) {
                            spoof_ok += 1;
                        }
                    }
                    GnssTrust::DegradedJamming => jammed += 1,
                    _ => rejected += 1,
                }
                if !m.outliers.is_empty() {
                    outlier_checks += 1;
                }
            } else {
                match loc.gnss(&fix) {
                    GnssTrust::Trusted => {
                        trusted += 1;
                        if spoof && frac > 0.31 {
                            spoof_ok += 1;
                        }
                    }
                    GnssTrust::DegradedJamming => jammed += 1,
                    _ => rejected += 1,
                }
            }
        }
        if k % 20 == 0 && !near.is_empty() {
            let (c, s) = (p1.theta.cos(), p1.theta.sin());
            let scan: Vec<(f64, f64)> = near
                .iter()
                .filter(|q| (q.0 - p1.x).powi(2) + (q.1 - p1.y).powi(2) < o.lidar_range_m.powi(2))
                .map(|q| {
                    let (dx, dy) = (q.0 - p1.x, q.1 - p1.y);
                    (c * dx + s * dy + r.g(0.05), -s * dx + c * dy + r.g(0.05))
                })
                .collect();
            if loc.lidar_scan(&scan) {
                lidar_fixes += 1;
            }
        }
        if o.radio && k % 20 == 0 {
            let heard: Vec<RfObservation> = txs
                .iter()
                .filter_map(|tx| {
                    let d = (tx.x - p1.x).hypot(tx.y - p1.y);
                    (d <= tx.range).then(|| RfObservation {
                        id: tx.id.clone(),
                        rssi_dbm: tx.p0 - 10.0 * tx.n * d.max(1.0).log10()
                            + rr.g(crate::rf::SHADOWING_DB),
                    })
                })
                .collect();
            let st = loc.status();
            let reliable = st.seconds_since_absolute_fix < 2.0
                && matches!(
                    st.last_fix_source,
                    Some(PositionSource::Gnss | PositionSource::Lidar | PositionSource::Terrain)
                );
            if reliable {
                // вивчаємо лише Wi-Fi (вишки вже в базі) і лише поки положення надійне
                let wifi: Vec<RfObservation> = heard
                    .iter()
                    .filter(|h| h.id.kind == EmitterKind::Wifi)
                    .cloned()
                    .collect();
                learner.record(st.pose.x, st.pose.y, &wifi);
            }
            since_learn += 2.0 * o.speed_mps;
            if since_learn >= 200.0 {
                since_learn = 0.0;
                learner.learn_into(&mut rf_map);
            }
            // поправки за радіо рідко (раз на 10 с): сусідні виміри майже однакові, частіші лише
            // створювали б хибну впевненість фільтра
            if !reliable && k % 100 == 0 {
                if let Some(f) = rf_map.locate(&heard, (loc.ekf.pose.x, loc.ekf.pose.y)) {
                    if loc.radio_fix(&f) {
                        radio_fixes += 1;
                    } else {
                        radio_rejected += 1;
                    }
                }
            }
        }
        if let Some(hm) = heights {
            since_profile += v * o.dt;
            since_terrain += v * o.dt;
            if since_profile >= 25.0 {
                since_profile = 0.0;
                if let Some(h) = hm.height(p1.x, p1.y) {
                    let est = loc.ekf.pose;
                    profile.push(((est.x, est.y), h + baro_bias + r.g(0.3)));
                }
            }
            let need = (o.terrain_window_m / 25.0) as usize;
            if since_terrain >= o.terrain_every_m && profile.len() >= need {
                since_terrain = 0.0;
                let tail = &profile[profile.len() - need..];
                let track: Vec<(f64, f64)> = tail.iter().map(|x| x.0).collect();
                let meas: Vec<f64> = tail.iter().map(|x| x.1).collect();
                match matcher.locate(hm, &track, &meas) {
                    Some(f) if f.distinctiveness >= 1.5 && f.score_m < 1.5 => {
                        let est = loc.ekf.pose;
                        // не приймати поправку, якщо вона суперечить уже точному положенню
                        let shift = (f.dx.powi(2) + f.dy.powi(2)).sqrt();
                        if shift <= 3.0 * loc.ekf.sigma_xy().max(5.0) {
                            loc.terrain_fix(est.x + f.dx, est.y + f.dy, matcher.step_m * 1.5);
                            terrain_fixes += 1;
                        } else {
                            terrain_rejected += 1;
                        }
                    }
                    _ => terrain_rejected += 1,
                }
            }
        }
        let e = loc.ekf.pose.dist(&p1);
        max_err = max_err.max(e);
        sum_err += e;
    }
    let last = truth[n - 1];
    Some(RouteSimResult {
        length_m: (n - 1) as f64 * step,
        duration_s: duration,
        landmarks_near_route: near.len(),
        lidar_fixes,
        terrain_fixes,
        terrain_rejected,
        final_error_fused_m: loc.ekf.pose.dist(&last),
        final_error_odometry_only_m: dead.pose.dist(&last),
        max_error_fused_m: max_err,
        mean_error_fused_m: sum_err / (n - 1) as f64,
        gnss_trusted: trusted,
        gnss_rejected_or_spoofed: rejected,
        gnss_jammed: jammed,
        spoofed_fixes_accepted: spoof_ok,
        constellation_outliers: outlier_checks,
        radio_emitters_learned: rf_map
            .emitters
            .values()
            .filter(|e| e.source == crate::rf::EmitterSource::Learned)
            .count(),
        radio_fixes,
        radio_rejected,
        events: loc.events.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hills(x: f64, y: f64) -> Option<f64> {
        Some(
            150.0
                + 12.0 * (x / 230.0).sin() * (y / 170.0).cos()
                + 6.0 * ((x + 2.0 * y) / 90.0).sin(),
        )
    }

    fn path() -> Vec<(f64, f64)> {
        // ламана з поворотами, ~6 км
        vec![
            (0.0, 0.0),
            (2000.0, 0.0),
            (2600.0, 900.0),
            (4200.0, 1100.0),
            (5200.0, 400.0),
        ]
    }

    #[test]
    fn landmarks_keep_position_and_spoofing_rejected() {
        let p = path();
        let pts = resample(&p, 30.0, 1e9);
        let lm: Vec<(f64, f64)> = pts
            .iter()
            .enumerate()
            .map(|(i, q)| {
                (
                    q.0 + 3.0 * (i as f64).sin(),
                    q.1 + if i % 2 == 0 { 12.0 } else { -14.0 },
                )
            })
            .collect();
        let r = simulate_route(&p, &lm, None, &RouteSimOptions::default()).unwrap();
        assert_eq!(r.spoofed_fixes_accepted, 0, "{r:?}");
        assert!(r.lidar_fixes > 50, "{r:?}");
        assert!(r.max_error_fused_m < 15.0, "{r:?}");
        assert!(
            r.final_error_fused_m < r.final_error_odometry_only_m,
            "{r:?}"
        );
    }

    #[test]
    fn gps_spoof_outvoted_by_other_constellations_without_lidar() {
        let o = RouteSimOptions {
            multi_gnss: true,
            ..Default::default()
        };
        let r = simulate_route(&path(), &[], None, &o).unwrap();
        assert_eq!(r.spoofed_fixes_accepted, 0, "{r:?}");
        assert!(r.constellation_outliers > 50, "{r:?}");
        // без лідара й рельєфу, але ГЛОНАСС/Galileo/BeiDou тримають положення під час підміни GPS
        assert!(r.max_error_fused_m < 40.0, "{r:?}");
        assert!(
            r.events.iter().any(|e| e.contains("GPS розходиться")),
            "{:?}",
            r.events
        );
        // узгоджена підміна всіх систем теж не проходить
        let all = RouteSimOptions {
            multi_gnss: true,
            spoof_all_systems: true,
            ..Default::default()
        };
        let r2 = simulate_route(&path(), &[], None, &all).unwrap();
        assert_eq!(r2.spoofed_fixes_accepted, 0, "{r2:?}");
    }

    #[test]
    fn radio_signals_limit_drift_under_spoofing_and_jamming() {
        // туди й назад тією самою дорогою: на зворотному шляху (під підміною й глушінням) точки Wi-Fi
        // уже вивчені. На новій дорозі вивчені точки не допомагають — лише бази передавачів.
        let mut p = path();
        let back: Vec<(f64, f64)> = p.iter().rev().skip(1).copied().collect();
        p.extend(back);
        let base = RouteSimOptions {
            max_length_m: 20_000.0,
            ..Default::default()
        };
        let without = simulate_route(&p, &[], None, &base).unwrap();
        let with = simulate_route(
            &p,
            &[],
            None,
            &RouteSimOptions {
                radio: true,
                ..base.clone()
            },
        )
        .unwrap();
        assert_eq!(with.spoofed_fixes_accepted, 0, "{with:?}");
        assert!(with.radio_emitters_learned > 10, "{with:?}");
        assert!(with.radio_fixes > 20, "{with:?}");
        assert!(
            with.max_error_fused_m < without.max_error_fused_m,
            "з радіо {with:?}\nбез {without:?}"
        );
    }

    #[test]
    fn terrain_alone_bounds_drift() {
        let r = simulate_route(
            &path(),
            &[],
            Some(&hills),
            &RouteSimOptions {
                attack_gnss: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.spoofed_fixes_accepted, 0, "{r:?}");
        assert!(r.terrain_fixes > 0, "{r:?}");
    }
}
