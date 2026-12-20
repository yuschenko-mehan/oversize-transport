//! Симуляція поїздки для демо й тестів: реальний шлях, шумна одометрія, лідар, GNSS з підміною.

use crate::ekf::Pose2;
use crate::gnss::{GnssFix, GnssTrust};
use crate::icp::Icp2d;
use crate::localizer::Localizer;
use serde::Serialize;

pub(crate) struct Rng(pub(crate) u64);
impl Rng {
    pub(crate) fn f(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    pub(crate) fn g(&mut self, s: f64) -> f64 {
        ((0..4).map(|_| self.f()).sum::<f64>() - 2.0) * s * 3f64.sqrt()
    }
}

/// Орієнтири вздовж дороги (опори, стовпи, кути будівель) у смузі довжиною `length` м.
pub fn landmarks(seed: u64, length: f64) -> Vec<(f64, f64)> {
    let mut r = Rng(seed.max(1) * 7919);
    let mut v = Vec::new();
    let mut x = 0.0;
    while x < length {
        v.push((x + r.g(1.0), 12.0 + r.g(2.0)));
        v.push((x + 8.0 + r.g(1.0), -14.0 + r.g(2.0)));
        if r.f() < 0.5 {
            v.push((x + 4.0, 25.0 + r.g(5.0)));
        }
        x += 15.0 + r.f() * 10.0;
    }
    v
}

#[derive(Clone, Debug, Serialize)]
pub struct SimResult {
    pub duration_s: f64,
    pub final_error_fused_m: f64,
    pub final_error_odometry_only_m: f64,
    pub max_error_fused_m: f64,
    pub gnss_trusted: usize,
    pub gnss_rejected_or_spoofed: usize,
    pub gnss_jammed: usize,
    /// Скільки підмінених фіксів було прийнято (має бути 0).
    pub spoofed_fixes_accepted: usize,
    pub events: Vec<String>,
}

/// Поїздка 2 хв зі швидкістю 10 м/с. З 40-ї до 80-ї секунди GNSS підміняється (зсув на 300 м),
/// з 90-ї до 110-ї — глушиться. Лідар звіряється з картою кожні 2 с.
pub fn simulate_drive(seed: u64, with_lidar: bool) -> SimResult {
    let mut r = Rng(seed.max(1));
    let dt = 0.1;
    let steps = 1200;
    let turn = |t: f64| 0.02 * (t / 15.0).sin();
    // справжня траєкторія і орієнтири вздовж неї
    let mut path = Vec::with_capacity(steps);
    let mut p = Pose2::new(0.0, 0.0, 0.0);
    for k in 0..steps {
        let t = k as f64 * dt;
        let w = turn(t);
        p.x += 10.0 * dt * (p.theta + w * dt / 2.0).cos();
        p.y += 10.0 * dt * (p.theta + w * dt / 2.0).sin();
        p.theta += w * dt;
        path.push(p);
    }
    let mut map = Vec::new();
    for (k, q) in path.iter().enumerate().step_by(18) {
        let (nx, ny) = (-q.theta.sin(), q.theta.cos());
        let l = 12.0 + r.g(2.0) + (k % 3) as f64;
        let rr = -14.0 + r.g(2.0);
        map.push((q.x + nx * l, q.y + ny * l));
        map.push((
            q.x + nx * rr + 4.0 * q.theta.cos(),
            q.y + ny * rr + 4.0 * q.theta.sin(),
        ));
    }
    let icp = with_lidar.then(|| Icp2d::new(map.clone()));
    let mut truth = Pose2::new(0.0, 0.0, 0.0);
    let mut loc = Localizer::new(truth, icp);
    let mut dead = crate::ekf::Ekf::new(truth, 2.0, 0.02);
    let (mut trusted, mut rejected, mut jammed, mut spoof_ok) = (0, 0, 0, 0);
    let mut max_err = 0.0f64;
    for k in 0..steps {
        let t = k as f64 * dt;
        let v = 10.0;
        let w = turn(t);
        truth.x += v * dt * (truth.theta + w * dt / 2.0).cos();
        truth.y += v * dt * (truth.theta + w * dt / 2.0).sin();
        truth.theta += w * dt;
        // одометрія з похибкою масштабу 1.5% і зміщенням гіроскопа
        let vm = v * 1.015 + r.g(0.05);
        let wm = w + 0.001 + r.g(0.001);
        loc.odometry(vm, wm, dt);
        dead.predict(vm, wm, dt);
        if k % 10 == 0 {
            let spoof = (40.0..80.0).contains(&t);
            let jam = (90.0..110.0).contains(&t);
            let fix = if jam {
                GnssFix {
                    t,
                    x: truth.x + r.g(30.0),
                    y: truth.y + r.g(30.0),
                    hdop: 15.0,
                    satellites: 3,
                }
            } else if spoof {
                // підміна: плавно наростаючий зсув, щоб обдурити простий фільтр
                let off = ((t - 40.0) * 15.0).min(300.0);
                GnssFix {
                    t,
                    x: truth.x + off,
                    y: truth.y + off * 0.5,
                    hdop: 0.9,
                    satellites: 12,
                }
            } else {
                GnssFix {
                    t,
                    x: truth.x + r.g(2.0),
                    y: truth.y + r.g(2.0),
                    hdop: 0.9,
                    satellites: 12,
                }
            };
            match loc.gnss(&fix) {
                GnssTrust::Trusted => {
                    trusted += 1;
                    if spoof && t > 41.0 {
                        spoof_ok += 1;
                    }
                }
                GnssTrust::DegradedJamming => jammed += 1,
                _ => rejected += 1,
            }
        }
        if with_lidar && k % 20 == 0 {
            let (c, s) = (truth.theta.cos(), truth.theta.sin());
            let scan: Vec<(f64, f64)> = map
                .iter()
                .filter(|p| ((p.0 - truth.x).powi(2) + (p.1 - truth.y).powi(2)).sqrt() < 40.0)
                .map(|p| {
                    let (dx, dy) = (p.0 - truth.x, p.1 - truth.y);
                    (c * dx + s * dy + r.g(0.05), -s * dx + c * dy + r.g(0.05))
                })
                .collect();
            loc.lidar_scan(&scan);
        }
        max_err = max_err.max(loc.ekf.pose.dist(&truth));
    }
    SimResult {
        duration_s: steps as f64 * dt,
        final_error_fused_m: loc.ekf.pose.dist(&truth),
        final_error_odometry_only_m: dead.pose.dist(&truth),
        max_error_fused_m: max_err,
        gnss_trusted: trusted,
        gnss_rejected_or_spoofed: rejected,
        gnss_jammed: jammed,
        spoofed_fixes_accepted: spoof_ok,
        events: loc.events.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoofing_is_rejected_and_lidar_keeps_position() {
        let res = simulate_drive(5, true);
        assert!(res.gnss_rejected_or_spoofed >= 20, "{res:?}");
        assert!(res.gnss_jammed >= 15, "{res:?}");
        assert!(res.max_error_fused_m < 10.0, "{res:?}");
        assert!(
            res.final_error_fused_m < res.final_error_odometry_only_m,
            "{res:?}"
        );
        assert_eq!(res.spoofed_fixes_accepted, 0, "{res:?}");
        // після кінця підміни й глушіння чесний GNSS знову приймається
        assert!(res.gnss_trusted > 45, "{res:?}");
        assert!(
            res.events.iter().any(|e| e.contains("підміна")),
            "{:?}",
            res.events
        );
    }

    #[test]
    fn without_lidar_spoofing_still_never_accepted() {
        let res = simulate_drive(9, false);
        // без лідара похибка зростає, але жоден підмінений фікс не прийнято
        assert_eq!(res.spoofed_fixes_accepted, 0, "{res:?}");
        assert!(res.events.iter().any(|e| e.contains("підміна")));
    }
}
