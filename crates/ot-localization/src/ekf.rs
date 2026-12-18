//! Розширений фільтр Калмана для положення на площині (x, y, курс).

use crate::wrap_angle;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Pose2 {
    pub x: f64,
    pub y: f64,
    pub theta: f64,
}

impl Pose2 {
    pub fn new(x: f64, y: f64, theta: f64) -> Self {
        Self { x, y, theta }
    }
    /// Перетворення точки з системи машини у світову.
    pub fn apply(&self, p: (f64, f64)) -> (f64, f64) {
        let (c, s) = (self.theta.cos(), self.theta.sin());
        (self.x + c * p.0 - s * p.1, self.y + s * p.0 + c * p.1)
    }
    pub fn dist(&self, o: &Pose2) -> f64 {
        ((self.x - o.x).powi(2) + (self.y - o.y).powi(2)).sqrt()
    }
}

pub type M3 = [[f64; 3]; 3];

fn mul(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

fn transpose(a: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = a[j][i];
        }
    }
    r
}

fn inv3(m: &M3) -> Option<M3> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let d = 1.0 / det;
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * d,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * d,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * d,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * d,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * d,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * d,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * d,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * d,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * d,
        ],
    ])
}

#[derive(Clone, Debug, Serialize)]
pub struct Ekf {
    pub pose: Pose2,
    pub cov: M3,
    /// Шум одометрії: частка пройденої відстані (σ) і шум кутової швидкості (рад/с/√Гц).
    pub odo_noise_frac: f64,
    pub gyro_noise: f64,
}

impl Ekf {
    pub fn new(pose: Pose2, sigma_xy: f64, sigma_theta: f64) -> Self {
        Self {
            pose,
            cov: [
                [sigma_xy * sigma_xy, 0.0, 0.0],
                [0.0, sigma_xy * sigma_xy, 0.0],
                [0.0, 0.0, sigma_theta * sigma_theta],
            ],
            odo_noise_frac: 0.02,
            gyro_noise: 0.004,
        }
    }

    /// Прогноз за швидкістю коліс `v` (м/с) і кутовою швидкістю гіроскопа `w` (рад/с).
    pub fn predict(&mut self, v: f64, w: f64, dt: f64) {
        let th = self.pose.theta;
        let d = v * dt;
        self.pose.x += d * (th + w * dt / 2.0).cos();
        self.pose.y += d * (th + w * dt / 2.0).sin();
        self.pose.theta = wrap_angle(th + w * dt);
        let f: M3 = [
            [1.0, 0.0, -d * th.sin()],
            [0.0, 1.0, d * th.cos()],
            [0.0, 0.0, 1.0],
        ];
        let sd = (self.odo_noise_frac * d.abs()).max(0.01);
        let sw = self.gyro_noise * dt.sqrt() + 0.0005 * (w * dt).abs();
        let (c, s) = (th.cos(), th.sin());
        // шум уздовж руху більший за поперечний
        let q: M3 = [
            [sd * sd * c * c + 1e-4, sd * sd * c * s, 0.0],
            [sd * sd * c * s, sd * sd * s * s + 1e-4, 0.0],
            [0.0, 0.0, sw * sw],
        ];
        let fp = mul(&f, &self.cov);
        let mut p = mul(&fp, &transpose(&f));
        for (i, row) in p.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v += q[i][j];
            }
        }
        self.cov = p;
    }

    /// Квадрат відстані Махаланобіса для вимірювання положення (x, y) з дисперсією `r` (м²).
    pub fn mahalanobis_xy(&self, z: (f64, f64), r: f64) -> f64 {
        let (dx, dy) = (z.0 - self.pose.x, z.1 - self.pose.y);
        let (a, b, d) = (self.cov[0][0] + r, self.cov[0][1], self.cov[1][1] + r);
        let det = a * d - b * b;
        if det <= 0.0 {
            return f64::INFINITY;
        }
        (d * dx * dx - 2.0 * b * dx * dy + a * dy * dy) / det
    }

    /// Оновлення за вимірюванням положення (x, y) з дисперсією `r` (м²) на кожну вісь.
    pub fn update_xy(&mut self, z: (f64, f64), r: f64) {
        let mut h = [[0.0; 3]; 3];
        h[0][0] = 1.0;
        h[1][1] = 1.0;
        let rr: M3 = [[r, 0.0, 0.0], [0.0, r, 0.0], [0.0, 0.0, 1.0]];
        let innov = [z.0 - self.pose.x, z.1 - self.pose.y, 0.0];
        self.apply_update(&h, &rr, innov);
    }

    /// Оновлення за повним положенням (з курсом), наприклад зі звірки лідара.
    pub fn update_pose(&mut self, z: Pose2, r_xy: f64, r_theta: f64) {
        let h: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let rr: M3 = [[r_xy, 0.0, 0.0], [0.0, r_xy, 0.0], [0.0, 0.0, r_theta]];
        let innov = [
            z.x - self.pose.x,
            z.y - self.pose.y,
            wrap_angle(z.theta - self.pose.theta),
        ];
        self.apply_update(&h, &rr, innov);
    }

    fn apply_update(&mut self, h: &M3, r: &M3, innov: [f64; 3]) {
        let ht = transpose(h);
        let mut s = mul(&mul(h, &self.cov), &ht);
        for (i, row) in s.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v += r[i][j];
            }
        }
        let Some(si) = inv3(&s) else { return };
        let k = mul(&mul(&self.cov, &ht), &si);
        let dx: Vec<f64> = (0..3)
            .map(|i| (0..3).map(|j| k[i][j] * innov[j]).sum())
            .collect();
        self.pose.x += dx[0];
        self.pose.y += dx[1];
        self.pose.theta = wrap_angle(self.pose.theta + dx[2]);
        let kh = mul(&k, h);
        let mut ikh = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                ikh[i][j] = if i == j { 1.0 } else { 0.0 } - kh[i][j];
            }
        }
        self.cov = mul(&ikh, &self.cov);
    }

    /// Оцінка похибки положення (1σ), м.
    pub fn sigma_xy(&self) -> f64 {
        ((self.cov[0][0] + self.cov[1][1]) / 2.0).max(0.0).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_drive_and_update() {
        let mut f = Ekf::new(Pose2::default(), 1.0, 0.01);
        for _ in 0..100 {
            f.predict(10.0, 0.0, 0.1);
        }
        assert!((f.pose.x - 100.0).abs() < 1e-6);
        let s0 = f.sigma_xy();
        f.update_xy((101.0, 0.5), 1.0);
        assert!(f.sigma_xy() < s0);
        assert!(f.pose.x > 100.0 && f.pose.x < 101.0);
        assert!(f.mahalanobis_xy((101.0, 0.5), 1.0) < f.mahalanobis_xy((300.0, 0.0), 1.0));
    }

    #[test]
    fn turning() {
        let mut f = Ekf::new(Pose2::default(), 0.1, 0.01);
        for _ in 0..100 {
            f.predict(std::f64::consts::PI / 2.0, std::f64::consts::PI / 20.0, 0.1);
        }
        // чверть кола радіусом 10 м
        assert!(
            (f.pose.x - 10.0).abs() < 0.1 && (f.pose.y - 10.0).abs() < 0.1,
            "{:?}",
            f.pose
        );
    }
}
