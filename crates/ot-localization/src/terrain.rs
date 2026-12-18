//! Звірка профілю висот з цифровою моделлю рельєфу (принцип TERCOM).
//! Висоту землі під машиною дає барометр + лідар (відстань до землі); абсолютне зміщення барометра
//! компенсується відніманням середнього.

use serde::Serialize;

pub trait HeightMap {
    /// Висота рельєфу в точці локальної системи (м).
    fn height(&self, x: f64, y: f64) -> Option<f64>;
}

impl<F: Fn(f64, f64) -> Option<f64>> HeightMap for F {
    fn height(&self, x: f64, y: f64) -> Option<f64> {
        self(x, y)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct TerrainFix {
    /// Поправка до положення за одометрією.
    pub dx: f64,
    pub dy: f64,
    /// Середнє абсолютне відхилення профілю, м.
    pub score_m: f64,
    /// Відношення другого найкращого результату до найкращого (>1.5 — однозначно).
    pub distinctiveness: f64,
}

pub struct TerrainMatcher {
    pub search_radius_m: f64,
    pub step_m: f64,
}

impl Default for TerrainMatcher {
    fn default() -> Self {
        Self {
            search_radius_m: 300.0,
            step_m: 10.0,
        }
    }
}

impl TerrainMatcher {
    /// `track` — точки шляху за одометрією, `measured` — виміряні висоти землі в цих точках.
    pub fn locate(
        &self,
        map: &dyn HeightMap,
        track: &[(f64, f64)],
        measured: &[f64],
    ) -> Option<TerrainFix> {
        if track.len() != measured.len() || track.len() < 8 {
            return None;
        }
        let mean_m = measured.iter().sum::<f64>() / measured.len() as f64;
        let n = (self.search_radius_m / self.step_m).round() as i64;
        let mut results: Vec<(f64, f64, f64)> = Vec::new();
        for i in -n..=n {
            for j in -n..=n {
                let (ox, oy) = (i as f64 * self.step_m, j as f64 * self.step_m);
                let mut h = Vec::with_capacity(track.len());
                for p in track {
                    match map.height(p.0 + ox, p.1 + oy) {
                        Some(v) => h.push(v),
                        None => break,
                    }
                }
                if h.len() != track.len() {
                    continue;
                }
                let mean_h = h.iter().sum::<f64>() / h.len() as f64;
                let mad = h
                    .iter()
                    .zip(measured)
                    .map(|(a, b)| ((a - mean_h) - (b - mean_m)).abs())
                    .sum::<f64>()
                    / h.len() as f64;
                results.push((mad, ox, oy));
            }
        }
        results.sort_by(|a, b| a.0.total_cmp(&b.0));
        let best = *results.first()?;
        // другий найкращий — щонайменше за 3 кроки від найкращого
        let second = results
            .iter()
            .find(|r| ((r.1 - best.1).powi(2) + (r.2 - best.2).powi(2)).sqrt() > 3.0 * self.step_m)
            .map(|r| r.0)
            .unwrap_or(f64::INFINITY);
        Some(TerrainFix {
            dx: best.1,
            dy: best.2,
            score_m: best.0,
            distinctiveness: second / best.0.max(0.05),
        })
    }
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

    #[test]
    fn finds_offset_on_hilly_terrain() {
        let truth_offset = (70.0, -40.0);
        // справжній шлях, а одометрія думає, що він зсунутий
        let track: Vec<(f64, f64)> = (0..60)
            .map(|k| (k as f64 * 25.0, 10.0 * (k as f64 / 10.0).sin()))
            .collect();
        let measured: Vec<f64> = track
            .iter()
            .map(|p| hills(p.0 + truth_offset.0, p.1 + truth_offset.1).unwrap() + 3.0)
            .collect();
        let fix = TerrainMatcher::default()
            .locate(&hills, &track, &measured)
            .unwrap();
        assert!(
            (fix.dx - truth_offset.0).abs() <= 10.0 && (fix.dy - truth_offset.1).abs() <= 10.0,
            "{fix:?}"
        );
        assert!(fix.score_m < 1.0);
    }
}
