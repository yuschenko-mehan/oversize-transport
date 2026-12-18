//! Модель поверхні землі з хмари точок (сітка мінімумів з фільтрацією).

use crate::cloud::PointCloud;
use crate::grid::Grid;

#[derive(Clone, Debug)]
pub struct GroundModel {
    /// Висота землі в кожній клітинці (після заповнення пропусків).
    pub height: Grid<f64>,
    /// Чи була клітинка виміряна (а не заповнена інтерполяцією).
    pub measured: Grid<bool>,
    /// Найбільший ухил у околі 3×3 кожної клітинки, градуси.
    pub local_max_slope: Grid<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct GroundParams {
    pub cell_m: f64,
    /// Найбільший ухил землі, який ще вважається рельєфом, а не об'єктом.
    pub max_slope_deg: f64,
    /// Додатковий допуск по висоті між сусідніми клітинками.
    pub step_tolerance_m: f64,
}

impl Default for GroundParams {
    fn default() -> Self {
        Self {
            cell_m: 1.0,
            max_slope_deg: 45.0,
            step_tolerance_m: 0.15,
        }
    }
}

impl GroundModel {
    pub fn estimate(cloud: &PointCloud, p: GroundParams) -> Option<Self> {
        let (x0, y0, x1, y1) = cloud.bounds_xy()?;
        let nx = (((x1 - x0) / p.cell_m).floor() as usize + 1).max(1);
        let ny = (((y1 - y0) / p.cell_m).floor() as usize + 1).max(1);
        let mut min_z: Grid<Option<f64>> = Grid::new(x0, y0, p.cell_m, nx, ny, None);
        for pt in &cloud.points {
            if let Some((i, j)) = min_z.index_of(pt.x, pt.y) {
                let c = min_z.get_mut(i, j);
                *c = Some(c.map_or(pt.z, |z| z.min(pt.z)));
            }
        }
        // Відкидаємо клітинки, мінімум яких значно вищий за сусідів (дах авто, щільна крона).
        let max_step = p.step_tolerance_m + p.cell_m * p.max_slope_deg.to_radians().tan();
        for _ in 0..3 {
            let snapshot = min_z.clone();
            for j in 0..ny {
                for i in 0..nx {
                    let Some(z) = *snapshot.get(i, j) else {
                        continue;
                    };
                    let mut ns: Vec<f64> = snapshot
                        .neighbors(i, j, 1)
                        .filter_map(|(a, b)| *snapshot.get(a, b))
                        .collect();
                    if ns.len() < 2 {
                        continue;
                    }
                    ns.sort_by(|a, b| a.total_cmp(b));
                    let low_quartile = ns[ns.len() / 4];
                    if z > low_quartile + max_step {
                        *min_z.get_mut(i, j) = None;
                    }
                }
            }
        }
        let measured = Grid {
            x0,
            y0,
            cell: p.cell_m,
            nx,
            ny,
            data: min_z.data.iter().map(|v| v.is_some()).collect(),
        };
        // Заповнення пропусків середнім сусідів, поки всі не заповнені.
        let mut h = min_z;
        for _ in 0..(nx + ny) {
            let snapshot = h.clone();
            let mut missing = 0;
            for j in 0..ny {
                for i in 0..nx {
                    if snapshot.get(i, j).is_some() {
                        continue;
                    }
                    let ns: Vec<f64> = snapshot
                        .neighbors(i, j, 1)
                        .filter_map(|(a, b)| *snapshot.get(a, b))
                        .collect();
                    if ns.is_empty() {
                        missing += 1;
                    } else {
                        *h.get_mut(i, j) = Some(ns.iter().sum::<f64>() / ns.len() as f64);
                    }
                }
            }
            if missing == 0 {
                break;
            }
        }
        let height = Grid {
            x0,
            y0,
            cell: p.cell_m,
            nx,
            ny,
            data: h.data.iter().map(|v| v.unwrap_or(0.0)).collect(),
        };
        let mut gm = Self {
            height,
            measured,
            local_max_slope: Grid::new(x0, y0, p.cell_m, nx, ny, 0.0),
        };
        let slope = gm.slope_deg();
        for j in 0..ny {
            for i in 0..nx {
                let m = slope
                    .neighbors(i, j, 1)
                    .map(|(a, b)| *slope.get(a, b))
                    .fold(*slope.get(i, j), f64::max);
                *gm.local_max_slope.get_mut(i, j) = m;
            }
        }
        Some(gm)
    }

    /// Поріг висоти над землею, вище якого точка вважається не землею.
    /// На крутих схилах поріг більший, щоб край рову чи насипу не ставав «предметом».
    pub fn nonground_threshold(&self, x: f64, y: f64) -> f64 {
        let s = self
            .local_max_slope
            .at(x, y)
            .copied()
            .unwrap_or(0.0)
            .min(60.0);
        (0.3 + self.height.cell * s.to_radians().tan()).min(1.8)
    }

    /// Висота над землею, якщо точка не є землею.
    pub fn above_ground(&self, x: f64, y: f64, z: f64) -> Option<f64> {
        let h = self.hag(x, y, z)?;
        (h > self.nonground_threshold(x, y)).then_some(h)
    }

    /// Висота землі в точці (білінійна інтерполяція між центрами клітинок).
    pub fn ground_at(&self, x: f64, y: f64) -> Option<f64> {
        let g = &self.height;
        let fx = (x - g.x0) / g.cell - 0.5;
        let fy = (y - g.y0) / g.cell - 0.5;
        if fx < -0.5 || fy < -0.5 || fx > g.nx as f64 - 0.5 || fy > g.ny as f64 - 0.5 {
            return None;
        }
        let i0 = fx.floor().clamp(0.0, (g.nx - 1) as f64) as usize;
        let j0 = fy.floor().clamp(0.0, (g.ny - 1) as f64) as usize;
        let i1 = (i0 + 1).min(g.nx - 1);
        let j1 = (j0 + 1).min(g.ny - 1);
        let tx = (fx - i0 as f64).clamp(0.0, 1.0);
        let ty = (fy - j0 as f64).clamp(0.0, 1.0);
        let a = g.get(i0, j0) * (1.0 - tx) + g.get(i1, j0) * tx;
        let b = g.get(i0, j1) * (1.0 - tx) + g.get(i1, j1) * tx;
        Some(a * (1.0 - ty) + b * ty)
    }

    /// Висота над землею для точки.
    pub fn hag(&self, x: f64, y: f64, z: f64) -> Option<f64> {
        self.ground_at(x, y).map(|g| z - g)
    }

    /// Ухил у градусах для кожної клітинки (центральні різниці).
    pub fn slope_deg(&self) -> Grid<f64> {
        let g = &self.height;
        let mut out = g.like(0.0);
        for j in 0..g.ny {
            for i in 0..g.nx {
                let il = i.saturating_sub(1);
                let ir = (i + 1).min(g.nx - 1);
                let jd = j.saturating_sub(1);
                let ju = (j + 1).min(g.ny - 1);
                let dx = if ir > il {
                    (g.get(ir, j) - g.get(il, j)) / ((ir - il) as f64 * g.cell)
                } else {
                    0.0
                };
                let dy = if ju > jd {
                    (g.get(i, ju) - g.get(i, jd)) / ((ju - jd) as f64 * g.cell)
                } else {
                    0.0
                };
                *out.get_mut(i, j) = (dx * dx + dy * dy).sqrt().atan().to_degrees();
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::Point;

    #[test]
    fn flat_ground_with_box() {
        let mut pts = Vec::new();
        for i in 0..40 {
            for j in 0..40 {
                let (x, y) = (i as f64 * 0.5, j as f64 * 0.5);
                // ящик 2x2 м висотою 1.6 м без точок землі під ним
                let in_box = (8.0..10.0).contains(&x) && (8.0..10.0).contains(&y);
                let z = if in_box { 1.6 } else { 0.1 * x / 20.0 };
                pts.push(Point {
                    x,
                    y,
                    z,
                    intensity: 0.0,
                });
            }
        }
        let gm =
            GroundModel::estimate(&PointCloud { points: pts }, GroundParams::default()).unwrap();
        let g = gm.ground_at(9.0, 9.0).unwrap();
        assert!(g < 0.3, "ящик потрапив у землю: {g}");
        assert!((gm.hag(9.0, 9.0, 1.6).unwrap() - 1.55).abs() < 0.2);
        let s = gm.slope_deg();
        assert!(*s.get(2, 2) < 2.0);
    }
}
