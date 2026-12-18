//! Звірка 2D-скану лідара з картою орієнтирів (ICP, точка-до-точки).

use crate::ekf::Pose2;
use crate::wrap_angle;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize)]
pub struct ScanMatch {
    pub pose: Pose2,
    pub rms_m: f64,
    pub inlier_ratio: f64,
    pub iterations: usize,
}

/// Карта орієнтирів (стовпи, кути будівель, огорожі, опори мостів) з сітковим індексом.
pub struct Icp2d {
    map: Vec<(f64, f64)>,
    cell: f64,
    index: HashMap<(i64, i64), Vec<usize>>,
    pub max_correspondence_m: f64,
    pub max_iterations: usize,
}

impl Icp2d {
    pub fn new(map: Vec<(f64, f64)>) -> Self {
        let cell = 5.0;
        let mut index: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, p) in map.iter().enumerate() {
            index
                .entry(((p.0 / cell).floor() as i64, (p.1 / cell).floor() as i64))
                .or_default()
                .push(i);
        }
        Self {
            map,
            cell,
            index,
            max_correspondence_m: 4.0,
            max_iterations: 40,
        }
    }

    fn nearest(&self, p: (f64, f64), max_d: f64) -> Option<(f64, f64)> {
        let (ci, cj) = (
            (p.0 / self.cell).floor() as i64,
            (p.1 / self.cell).floor() as i64,
        );
        let r = (max_d / self.cell).ceil() as i64;
        let mut best: Option<((f64, f64), f64)> = None;
        for di in -r..=r {
            for dj in -r..=r {
                if let Some(v) = self.index.get(&(ci + di, cj + dj)) {
                    for &k in v {
                        let q = self.map[k];
                        let d = (q.0 - p.0).powi(2) + (q.1 - p.1).powi(2);
                        if d <= max_d * max_d && best.is_none_or(|b| d < b.1) {
                            best = Some((q, d));
                        }
                    }
                }
            }
        }
        best.map(|b| b.0)
    }

    /// `scan` — точки в системі машини; `guess` — початкове положення (з одометрії).
    pub fn match_scan(&self, scan: &[(f64, f64)], guess: Pose2) -> Option<ScanMatch> {
        if scan.len() < 3 {
            return None;
        }
        let mut pose = guess;
        let mut max_d = self.max_correspondence_m;
        let mut last = (0.0, 0usize);
        for it in 0..self.max_iterations {
            let mut pairs = Vec::new();
            for &s in scan {
                let w = pose.apply(s);
                if let Some(m) = self.nearest(w, max_d) {
                    pairs.push((w, m));
                }
            }
            if pairs.len() < 3 {
                return None;
            }
            let n = pairs.len() as f64;
            let (mut sx, mut sy, mut mx, mut my) = (0.0, 0.0, 0.0, 0.0);
            for (s, m) in &pairs {
                sx += s.0;
                sy += s.1;
                mx += m.0;
                my += m.1;
            }
            let (sx, sy, mx, my) = (sx / n, sy / n, mx / n, my / n);
            let (mut num, mut den) = (0.0, 0.0);
            for (s, m) in &pairs {
                let (ax, ay) = (s.0 - sx, s.1 - sy);
                let (bx, by) = (m.0 - mx, m.1 - my);
                num += ax * by - ay * bx;
                den += ax * bx + ay * by;
            }
            let dth = num.atan2(den);
            let (c, si) = (dth.cos(), dth.sin());
            // поворот навколо центроїда скану, потім зсув до центроїда карти
            let tx = mx - (c * sx - si * sy);
            let ty = my - (si * sx + c * sy);
            let (nx, ny) = (c * pose.x - si * pose.y + tx, si * pose.x + c * pose.y + ty);
            pose = Pose2::new(nx, ny, wrap_angle(pose.theta + dth));
            let rms = (pairs
                .iter()
                .map(|(s, m)| (s.0 - m.0).powi(2) + (s.1 - m.1).powi(2))
                .sum::<f64>()
                / n)
                .sqrt();
            last = (rms, pairs.len());
            if dth.abs() < 1e-5 && tx.abs() + ty.abs() < 1e-3 * (1.0 + nx.abs() + ny.abs()) * 1e-3 {
                return Some(ScanMatch {
                    pose,
                    rms_m: rms,
                    inlier_ratio: pairs.len() as f64 / scan.len() as f64,
                    iterations: it + 1,
                });
            }
            max_d = (max_d * 0.85).max(1.0);
        }
        Some(ScanMatch {
            pose,
            rms_m: last.0,
            inlier_ratio: last.1 as f64 / scan.len() as f64,
            iterations: self.max_iterations,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::landmarks;

    #[test]
    fn recovers_offset_pose() {
        let map = landmarks(1, 400.0);
        let truth = Pose2::new(120.0, 3.0, 0.3);
        let (c, s) = (truth.theta.cos(), truth.theta.sin());
        // скан: орієнтири в радіусі 40 м, у системі машини
        let scan: Vec<(f64, f64)> = map
            .iter()
            .filter(|p| ((p.0 - truth.x).powi(2) + (p.1 - truth.y).powi(2)).sqrt() < 50.0)
            .map(|p| {
                let (dx, dy) = (p.0 - truth.x, p.1 - truth.y);
                (c * dx + s * dy, -s * dx + c * dy)
            })
            .collect();
        assert!(scan.len() > 6, "{}", scan.len());
        let icp = Icp2d::new(map);
        let m = icp.match_scan(&scan, Pose2::new(122.0, 1.5, 0.26)).unwrap();
        assert!(m.pose.dist(&truth) < 0.1, "{:?}", m);
        assert!((m.pose.theta - truth.theta).abs() < 0.01);
        assert!(m.inlier_ratio > 0.9);
    }
}
