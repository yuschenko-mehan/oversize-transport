//! Ознаки рельєфу (насипи, окопи/рови) та перешкоди (дерева, предмети, дроти).

use crate::cloud::PointCloud;
use crate::grid::{components, principal_extent, Grid};
use crate::ground::GroundModel;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ReliefKind {
    /// Насип, вал, бруствер (у т.ч. фортифікаційні насипи після бойових дій).
    Embankment,
    /// Окоп, рів, канава, вирва.
    Trench,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReliefFeature {
    pub kind: ReliefKind,
    pub center: (f64, f64),
    pub length_m: f64,
    pub width_m: f64,
    pub orientation_deg: f64,
    /// Висота (для насипу) або глибина (для окопу), м.
    pub magnitude_m: f64,
    pub cells: Vec<(usize, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ObstacleKind {
    /// Дерево або група дерев.
    Tree,
    /// Ліс, лісосмуга (велика група дерев).
    Forest,
    /// Предмет на землі (авто, камінь, уламки, стовп).
    Object,
    /// Щось над дорогою з порожнечею під ним: дроти, гілки, проліт мосту.
    Overhead,
}

#[derive(Clone, Debug, Serialize)]
pub struct Obstacle {
    pub kind: ObstacleKind,
    pub center: (f64, f64),
    pub bbox: (f64, f64, f64, f64),
    pub max_height_m: f64,
    /// Для навислих об'єктів — найнижча точка над землею.
    pub min_height_m: f64,
    pub points: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct ReliefParams {
    pub smooth_radius_cells: usize,
    pub min_magnitude_m: f64,
    pub min_length_m: f64,
    pub min_aspect: f64,
}

impl Default for ReliefParams {
    fn default() -> Self {
        Self {
            smooth_radius_cells: 8,
            min_magnitude_m: 0.7,
            min_length_m: 6.0,
            min_aspect: 2.0,
        }
    }
}

/// Пошук видовжених підвищень і заглиблень відносно згладженого рельєфу.
pub fn detect_relief_features(gm: &GroundModel, p: ReliefParams) -> Vec<ReliefFeature> {
    let g = &gm.height;
    let r = p.smooth_radius_cells as isize;
    let mut relief = g.like(0.0);
    for j in 0..g.ny {
        for i in 0..g.nx {
            let (mut s, mut n) = (0.0, 0usize);
            for dj in -r..=r {
                for di in -r..=r {
                    let (a, b) = (i as isize + di, j as isize + dj);
                    if a >= 0 && b >= 0 && (a as usize) < g.nx && (b as usize) < g.ny {
                        s += g.get(a as usize, b as usize);
                        n += 1;
                    }
                }
            }
            *relief.get_mut(i, j) = g.get(i, j) - s / n as f64;
        }
    }
    let mut out = Vec::new();
    for (kind, sign) in [(ReliefKind::Embankment, 1.0), (ReliefKind::Trench, -1.0)] {
        let thr = if kind == ReliefKind::Trench {
            p.min_magnitude_m * 0.8
        } else {
            p.min_magnitude_m
        };
        let mask = Grid {
            x0: g.x0,
            y0: g.y0,
            cell: g.cell,
            nx: g.nx,
            ny: g.ny,
            data: relief.data.iter().map(|v| v * sign > thr).collect(),
        };
        for comp in components(&mask) {
            let pts: Vec<(f64, f64)> = comp.iter().map(|&(i, j)| g.center(i, j)).collect();
            let (len, wid, ang) = principal_extent(&pts);
            let len = len + g.cell;
            let wid = wid + g.cell;
            if len < p.min_length_m || len / wid < p.min_aspect {
                continue;
            }
            let magnitude = comp
                .iter()
                .map(|&(i, j)| relief.get(i, j) * sign)
                .fold(0.0, f64::max);
            let n = pts.len() as f64;
            let center = (
                pts.iter().map(|p| p.0).sum::<f64>() / n,
                pts.iter().map(|p| p.1).sum::<f64>() / n,
            );
            out.push(ReliefFeature {
                kind,
                center,
                length_m: len,
                width_m: wid,
                orientation_deg: ang,
                magnitude_m: magnitude,
                cells: comp,
            });
        }
    }
    out
}

/// Пошук перешкод над землею.
pub fn detect_obstacles(cloud: &PointCloud, gm: &GroundModel) -> Vec<Obstacle> {
    let g = &gm.height;
    // Для кожної клітинки — висоти над землею не-земляних точок.
    let mut hags: Grid<Vec<f64>> = g.like(Vec::new());
    for p in &cloud.points {
        if let (Some((i, j)), Some(h)) = (g.index_of(p.x, p.y), gm.above_ground(p.x, p.y, p.z)) {
            hags.get_mut(i, j).push(h);
        }
    }
    let min_h = |v: &Vec<f64>| v.iter().cloned().fold(f64::MAX, f64::min);
    let max_h = |v: &Vec<f64>| v.iter().cloned().fold(0.0, f64::max);
    let mask = |f: &dyn Fn(&Vec<f64>) -> bool| Grid {
        x0: g.x0,
        y0: g.y0,
        cell: g.cell,
        nx: g.nx,
        ny: g.ny,
        data: hags.data.iter().map(f).collect::<Vec<bool>>(),
    };
    // стоячі об'єкти: є точки біля землі
    let standing = mask(&|v| !v.is_empty() && min_h(v) < 2.0);
    // висока рослинність з околом 2 клітинки: крони над дорогою не плутаємо з дротами
    let tall = mask(&|v| !v.is_empty() && min_h(v) < 2.0 && max_h(v) >= 3.0);
    let mut near_tall = tall.like(false);
    for j in 0..g.ny {
        for i in 0..g.nx {
            if *tall.get(i, j) {
                *near_tall.get_mut(i, j) = true;
                let ns: Vec<_> = tall.neighbors(i, j, 2).collect();
                for (a, b) in ns {
                    *near_tall.get_mut(a, b) = true;
                }
            }
        }
    }
    let mut overhead = mask(&|v| !v.is_empty() && min_h(v) >= 2.0);
    for (o, n) in overhead.data.iter_mut().zip(&near_tall.data) {
        *o = *o && !*n;
    }
    let mut out = Vec::new();
    for (mask, is_overhead) in [(standing, false), (overhead, true)] {
        for comp in components(&mask) {
            let mut bbox = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            let (mut maxh, mut minh, mut n) = (0.0f64, f64::MAX, 0usize);
            for &(i, j) in &comp {
                let (cx, cy) = g.center(i, j);
                bbox = (
                    bbox.0.min(cx - g.cell / 2.0),
                    bbox.1.min(cy - g.cell / 2.0),
                    bbox.2.max(cx + g.cell / 2.0),
                    bbox.3.max(cy + g.cell / 2.0),
                );
                for &h in hags.get(i, j) {
                    maxh = maxh.max(h);
                    minh = minh.min(h);
                    n += 1;
                }
            }
            if n < 3 {
                continue; // поодинокі точки — шум
            }
            let area = comp.len() as f64 * g.cell * g.cell;
            let kind = if is_overhead {
                ObstacleKind::Overhead
            } else if maxh >= 3.0 && area >= 60.0 {
                ObstacleKind::Forest
            } else if maxh >= 3.0 {
                ObstacleKind::Tree
            } else {
                ObstacleKind::Object
            };
            out.push(Obstacle {
                kind,
                center: ((bbox.0 + bbox.2) / 2.0, (bbox.1 + bbox.3) / 2.0),
                bbox,
                max_height_m: maxh,
                min_height_m: minh,
                points: n,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::GroundParams;
    use crate::synthetic::{demo_scene, SceneLayout};

    #[test]
    fn finds_berm_trench_forest_wire() {
        let layout = SceneLayout::default();
        let cloud = demo_scene(&layout, 42);
        let gm = GroundModel::estimate(&cloud, GroundParams::default()).unwrap();
        let relief = detect_relief_features(&gm, ReliefParams::default());
        let berm = relief
            .iter()
            .find(|r| r.kind == ReliefKind::Embankment)
            .expect("насип не знайдено");
        assert!(
            (berm.center.0 - layout.berm_x).abs() < 4.0,
            "{:?}",
            berm.center
        );
        assert!(berm.magnitude_m > 1.0);
        assert!(
            relief.iter().any(|r| r.kind == ReliefKind::Trench),
            "окоп не знайдено"
        );
        let obs = detect_obstacles(&cloud, &gm);
        assert!(
            obs.iter().any(|o| o.kind == ObstacleKind::Forest),
            "ліс не знайдено: {obs:?}"
        );
        let wire = obs
            .iter()
            .find(|o| o.kind == ObstacleKind::Overhead)
            .expect("дріт не знайдено");
        assert!(
            (wire.min_height_m - layout.wire_height).abs() < 0.3,
            "{}",
            wire.min_height_m
        );
        assert!(obs.iter().any(|o| o.kind == ObstacleKind::Object));
    }
}
