//! Перевірка габаритного коридору вздовж наміченої траєкторії.

use crate::cloud::PointCloud;
use crate::features::{detect_relief_features, ReliefKind, ReliefParams};
use crate::ground::GroundModel;
use ot_core::geo::point_segment_distance;
use serde::Serialize;

/// Габарит автопоїзда для перевірки коридору.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Envelope {
    pub width_m: f64,
    pub height_m: f64,
    /// Запас по висоті.
    pub height_margin_m: f64,
    /// Запас по ширині з кожного боку.
    pub side_margin_m: f64,
    /// Найбільший поздовжній ухил, %.
    pub max_grade_pct: f64,
    /// Найбільший поперечний ухил, %.
    pub max_cross_slope_pct: f64,
}

impl Envelope {
    pub fn from_convoy(c: &ot_core::Convoy, height_margin_m: f64, side_margin_m: f64) -> Self {
        Self {
            width_m: c.width_m,
            height_m: c.height_m,
            height_margin_m,
            side_margin_m,
            max_grade_pct: 8.0,
            max_cross_slope_pct: 5.0,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ClearanceIssue {
    pub station_m: f64,
    pub description: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClearanceReport {
    pub path_length_m: f64,
    /// Найменший вільний простір по висоті над дорогою (None — нічого над дорогою).
    pub min_overhead_m: Option<f64>,
    pub min_overhead_station_m: Option<f64>,
    /// Найменша вільна ширина між перешкодами з боків.
    pub min_free_width_m: f64,
    pub max_grade_pct: f64,
    pub max_cross_slope_pct: f64,
    pub issues: Vec<ClearanceIssue>,
    pub passable: bool,
}

fn station_and_offset(path: &[(f64, f64)], p: (f64, f64)) -> (f64, f64) {
    let mut best = (f64::MAX, 0.0, 0.0);
    let mut acc = 0.0;
    for w in path.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let d = point_segment_distance(p, a, b);
        if d < best.0 {
            let t = if len > 0.0 {
                (((p.0 - a.0) * (b.0 - a.0) + (p.1 - a.1) * (b.1 - a.1)) / (len * len))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let side = ((b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)).signum();
            best = (d, acc + t * len, side * d);
        }
        acc += len;
    }
    (best.1, best.2)
}

/// Аналіз коридору: висота над дорогою, вільна ширина, ухили, насипи/окопи на шляху.
pub fn analyze_corridor(
    cloud: &PointCloud,
    gm: &GroundModel,
    path: &[(f64, f64)],
    env: &Envelope,
) -> ClearanceReport {
    let path_len: f64 = path
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    let half = env.width_m / 2.0 + env.side_margin_m;
    let look = half + 3.0;
    let bins = (path_len.ceil() as usize).max(1);
    let mut left = vec![look; bins];
    let mut right = vec![look; bins];
    let mut min_overhead: Option<(f64, f64)> = None;
    let mut issues = Vec::new();

    for p in &cloud.points {
        let Some(h) = gm.above_ground(p.x, p.y, p.z) else {
            continue;
        };
        let (st, off) = station_and_offset(path, (p.x, p.y));
        if st <= 0.0 || st >= path_len || off.abs() > look {
            continue;
        }
        let bin = (st as usize).min(bins - 1);
        let overhead = h >= 2.0;
        if overhead && off.abs() <= half {
            if min_overhead.is_none_or(|(m, _)| h < m) {
                min_overhead = Some((h, st));
            }
        } else if !overhead {
            if off >= 0.0 {
                left[bin] = left[bin].min(off);
            } else {
                right[bin] = right[bin].min(-off);
            }
        }
    }

    let mut min_free = f64::MAX;
    for b in 0..bins {
        let free = left[b] + right[b];
        if free < min_free {
            min_free = free;
        }
        if left[b] < half || right[b] < half {
            issues.push(ClearanceIssue {
                station_m: b as f64 + 0.5,
                description: format!(
                    "перешкода в габариті: зліва {:.1} м, справа {:.1} м від осі, потрібно по {:.1} м",
                    left[b], right[b], half
                ),
            });
        }
    }
    // зливаємо послідовні зауваження про ширину в одне
    issues.dedup_by(|a, b| {
        (a.station_m - b.station_m).abs() < 3.0
            && a.description.starts_with("перешкода")
            && b.description.starts_with("перешкода")
    });

    let need_h = env.height_m + env.height_margin_m;
    if let Some((h, st)) = min_overhead {
        if h < need_h {
            issues.push(ClearanceIssue {
                station_m: st,
                description: format!("над дорогою лише {h:.2} м вільної висоти, потрібно {need_h:.2} м (дріт, гілки або проліт)"),
            });
        }
    }

    // ухили по осі та поперек
    let (mut max_grade, mut max_cross) = (0.0f64, 0.0f64);
    let step = 2.0;
    let mut s = 0.0;
    let sample = |s: f64| -> Option<((f64, f64), (f64, f64))> {
        let mut acc = 0.0;
        for w in path.windows(2) {
            let len = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
            if acc + len >= s && len > 0.0 {
                let t = (s - acc) / len;
                let d = ((w[1].0 - w[0].0) / len, (w[1].1 - w[0].1) / len);
                return Some((
                    (
                        w[0].0 + t * (w[1].0 - w[0].0),
                        w[0].1 + t * (w[1].1 - w[0].1),
                    ),
                    d,
                ));
            }
            acc += len;
        }
        None
    };
    while s + step <= path_len {
        if let (Some((p0, d)), Some((p1, _))) = (sample(s), sample(s + step)) {
            if let (Some(z0), Some(z1)) = (gm.ground_at(p0.0, p0.1), gm.ground_at(p1.0, p1.1)) {
                let g = ((z1 - z0) / step * 100.0).abs();
                if g > max_grade {
                    max_grade = g;
                }
                if g > env.max_grade_pct {
                    issues.push(ClearanceIssue {
                        station_m: s,
                        description: format!(
                            "поздовжній ухил {g:.1}% більший за допустимий {:.1}%",
                            env.max_grade_pct
                        ),
                    });
                }
            }
            let n = (-d.1, d.0);
            let w = env.width_m / 2.0;
            if let (Some(zl), Some(zr)) = (
                gm.ground_at(p0.0 + n.0 * w, p0.1 + n.1 * w),
                gm.ground_at(p0.0 - n.0 * w, p0.1 - n.1 * w),
            ) {
                let c = ((zl - zr) / env.width_m * 100.0).abs();
                max_cross = max_cross.max(c);
                if c > env.max_cross_slope_pct {
                    issues.push(ClearanceIssue {
                        station_m: s,
                        description: format!(
                            "поперечний ухил {c:.1}% — ризик перекидання (допустимо {:.1}%)",
                            env.max_cross_slope_pct
                        ),
                    });
                }
            }
        }
        s += step;
    }

    // насипи й окопи на самому шляху
    for f in detect_relief_features(gm, ReliefParams::default()) {
        let on_path = f.cells.iter().any(|&(i, j)| {
            let c = gm.height.center(i, j);
            station_and_offset(path, c).1.abs() <= half
        });
        if on_path {
            let (st, _) = station_and_offset(path, f.center);
            let what = match f.kind {
                ReliefKind::Embankment => format!("насип/вал висотою {:.1} м", f.magnitude_m),
                ReliefKind::Trench => format!("окоп/рів глибиною {:.1} м", f.magnitude_m),
            };
            issues.push(ClearanceIssue { station_m: st, description: format!("{what} на шляху; не заїжджати — можливе мінування, об'їзд лише перевіреними дорогами") });
        }
    }

    issues.sort_by(|a, b| a.station_m.total_cmp(&b.station_m));
    let passable = issues.is_empty();
    ClearanceReport {
        path_length_m: path_len,
        min_overhead_m: min_overhead.map(|m| m.0),
        min_overhead_station_m: min_overhead.map(|m| m.1),
        min_free_width_m: if min_free == f64::MAX { 0.0 } else { min_free },
        max_grade_pct: max_grade,
        max_cross_slope_pct: max_cross,
        issues,
        passable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::GroundParams;
    use crate::synthetic::{demo_scene, SceneLayout};

    fn env(height: f64, width: f64) -> Envelope {
        Envelope {
            width_m: width,
            height_m: height,
            height_margin_m: 0.1,
            side_margin_m: 0.25,
            max_grade_pct: 8.0,
            max_cross_slope_pct: 5.0,
        }
    }

    #[test]
    fn wire_blocks_tall_load_only() {
        let l = SceneLayout::default();
        let cloud = demo_scene(&l, 7);
        let gm = GroundModel::estimate(&cloud, GroundParams::default()).unwrap();
        let path = [(2.0, 0.0), (78.0, 0.0)];
        let low = analyze_corridor(&cloud, &gm, &path, &env(3.5, 3.0));
        assert!(low.passable, "{:?}", low.issues);
        let oh = low.min_overhead_m.unwrap();
        assert!((oh - l.wire_height).abs() < 0.3, "{oh}");
        let tall = analyze_corridor(&cloud, &gm, &path, &env(4.6, 3.0));
        assert!(!tall.passable);
        assert!(tall
            .issues
            .iter()
            .any(|i| i.description.contains("вільної висоти")));
    }

    #[test]
    fn wide_load_hits_object_and_berm_path_flagged() {
        let l = SceneLayout::default();
        let cloud = demo_scene(&l, 7);
        let gm = GroundModel::estimate(&cloud, GroundParams::default()).unwrap();
        let wide = analyze_corridor(&cloud, &gm, &[(2.0, 0.0), (78.0, 0.0)], &env(3.5, 5.6));
        assert!(
            wide.issues
                .iter()
                .any(|i| i.description.contains("перешкода в габариті")),
            "{:?}",
            wide.issues
        );
        // шлях через насип поза дорогою
        let off = analyze_corridor(&cloud, &gm, &[(20.0, -12.0), (40.0, -12.0)], &env(3.0, 3.0));
        assert!(
            off.issues.iter().any(|i| i.description.contains("насип")),
            "{:?}",
            off.issues
        );
    }
}
