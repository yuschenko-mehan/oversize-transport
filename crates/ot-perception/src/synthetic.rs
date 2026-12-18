//! Синтетична сцена для демо й тестів: дорога, насип, окоп, ліс, дріт над дорогою, предмет.

use crate::cloud::{Point, PointCloud};
use crate::rng::XorShift;

/// Розташування об'єктів сцени. Дорога йде вздовж осі x по y∈[-4, 4].
#[derive(Clone, Debug)]
pub struct SceneLayout {
    pub length: f64,
    pub half_width: f64,
    /// Насип поперек ділянки поза дорогою (x, висота).
    pub berm_x: f64,
    pub berm_height: f64,
    /// Окоп паралельно дорозі.
    pub trench_y: f64,
    /// Ліс: прямокутник.
    pub forest: (f64, f64, f64, f64),
    /// Дріт поперек дороги.
    pub wire_x: f64,
    pub wire_height: f64,
    /// Предмет на узбіччі.
    pub object: (f64, f64),
    pub grade: f64,
}

impl Default for SceneLayout {
    fn default() -> Self {
        Self {
            length: 80.0,
            half_width: 25.0,
            berm_x: 30.0,
            berm_height: 2.0,
            trench_y: -16.0,
            forest: (50.0, 8.0, 75.0, 22.0),
            wire_x: 62.0,
            wire_height: 4.4,
            object: (20.0, 3.0),
            grade: 0.02,
        }
    }
}

impl SceneLayout {
    pub fn ground_z(&self, x: f64, y: f64) -> f64 {
        let mut z = self.grade * x;
        // насип: трикутний профіль шириною 6 м поза дорогою, кінці плавно сходять на нуль
        if y < -6.0 && y > -22.0 {
            let d = (x - self.berm_x).abs();
            let taper = ((y + 22.0).min(-6.0 - y) / 2.0).min(1.0);
            if d < 3.0 {
                z += self.berm_height * taper * (1.0 - d / 3.0);
            }
        }
        // окоп: глибина 1.5 м, дно 1 м, похилі стінки по 1.5 м, вздовж x від 5 до 24 (не перетинає насип)
        let d = (y - self.trench_y).abs();
        if (5.0..24.0).contains(&x) && d < 2.0 {
            z -= if d < 0.5 { 1.5 } else { 1.5 * (2.0 - d) / 1.5 };
        }
        z
    }
}

/// Генерує хмару точок (~1 точка на 0.25 м²) з шумом лідара.
pub fn demo_scene(l: &SceneLayout, seed: u64) -> PointCloud {
    let mut rng = XorShift::new(seed);
    let mut pts = Vec::new();
    let step = 0.5;
    let nx = (l.length / step) as usize;
    let ny = (2.0 * l.half_width / step) as usize;
    for i in 0..nx {
        for j in 0..ny {
            let x = i as f64 * step + rng.range(0.0, step);
            let y = -l.half_width + j as f64 * step + rng.range(0.0, step);
            let gz = l.ground_z(x, y);
            let on_road = y.abs() < 4.0;
            pts.push(Point {
                x,
                y,
                z: gz + rng.gauss(0.02),
                intensity: if on_road { 20.0 } else { 45.0 },
            });
            // ліс: стовбури і крони
            let (fx0, fy0, fx1, fy1) = l.forest;
            if x > fx0 && x < fx1 && y > fy0 && y < fy1 && rng.f64() < 0.7 {
                // підлісок і стовбури біля землі, крони вгорі
                let h = if rng.f64() < 0.4 {
                    rng.range(0.6, 2.5)
                } else {
                    rng.range(4.0, 14.0)
                };
                pts.push(Point {
                    x,
                    y,
                    z: gz + h,
                    intensity: 60.0,
                });
            }
        }
    }
    // дріт: провисла лінія поперек дороги з точками кожні 5 см
    let mut y = -l.half_width;
    while y < l.half_width {
        let sag = 0.3 * (1.0 - (y / l.half_width).powi(2));
        pts.push(Point {
            x: l.wire_x + rng.gauss(0.01),
            y,
            z: l.ground_z(l.wire_x, y) + l.wire_height + 0.3 - sag,
            intensity: 90.0,
        });
        y += 0.05;
    }
    // предмет 1.2 x 1.2 x 1.5 м
    let (ox, oy) = l.object;
    let mut k = 0.0;
    while k < 1.2 {
        let mut m = 0.0;
        while m < 1.2 {
            let gz = l.ground_z(ox + k, oy + m);
            pts.push(Point {
                x: ox + k,
                y: oy + m,
                z: gz + 1.5,
                intensity: 80.0,
            });
            pts.push(Point {
                x: ox + k,
                y: oy + m,
                z: gz + 0.8,
                intensity: 80.0,
            });
            m += 0.2;
        }
        k += 0.2;
    }
    PointCloud { points: pts }
}
