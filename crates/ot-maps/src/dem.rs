//! Цифрова модель рельєфу (DEM) у форматі ESRI ASCII Grid з координатами в градусах.

use ot_core::{Error, LatLon, Result};

#[derive(Clone, Debug)]
pub struct Dem {
    pub ncols: usize,
    pub nrows: usize,
    /// Південно-західний кут.
    pub xll: f64,
    pub yll: f64,
    pub cell_deg: f64,
    pub nodata: f64,
    /// Рядки з півночі на південь, як у файлі.
    pub data: Vec<f64>,
}

impl Dem {
    pub fn parse_asc(text: &str) -> Result<Self> {
        let mut header = std::collections::HashMap::new();
        let mut lines = text.lines().peekable();
        while let Some(l) = lines.peek() {
            let mut it = l.split_whitespace();
            let (Some(k), Some(v)) = (it.next(), it.next()) else {
                break;
            };
            let k = k.to_ascii_lowercase();
            if k.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                header.insert(
                    k,
                    v.parse::<f64>()
                        .map_err(|_| Error::invalid(format!("DEM: заголовок {l}")))?,
                );
                lines.next();
            } else {
                break;
            }
        }
        let get = |k: &str| {
            header
                .get(k)
                .copied()
                .ok_or_else(|| Error::invalid(format!("DEM: немає {k}")))
        };
        let ncols = get("ncols")? as usize;
        let nrows = get("nrows")? as usize;
        let cell = get("cellsize")?;
        let (xll, yll) = match (header.get("xllcorner"), header.get("xllcenter")) {
            (Some(x), _) => (*x, get("yllcorner")?),
            (None, Some(x)) => (x - cell / 2.0, get("yllcenter")? - cell / 2.0),
            _ => return Err(Error::invalid("DEM: немає xllcorner")),
        };
        let nodata = header.get("nodata_value").copied().unwrap_or(-9999.0);
        let data: Vec<f64> = lines
            .flat_map(|l| l.split_whitespace())
            .map(|v| {
                v.parse::<f64>()
                    .map_err(|_| Error::invalid("DEM: значення не число"))
            })
            .collect::<Result<_>>()?;
        if data.len() != ncols * nrows {
            return Err(Error::invalid(format!(
                "DEM: очікувалось {} значень, є {}",
                ncols * nrows,
                data.len()
            )));
        }
        Ok(Self {
            ncols,
            nrows,
            xll,
            yll,
            cell_deg: cell,
            nodata,
            data,
        })
    }

    pub fn load(path: &std::path::Path) -> Result<Self> {
        Self::parse_asc(&std::fs::read_to_string(path)?)
    }

    fn value(&self, col: usize, row_from_south: usize) -> Option<f64> {
        let row = self.nrows - 1 - row_from_south;
        let v = self.data[row * self.ncols + col];
        (v != self.nodata).then_some(v)
    }

    /// Висота над рівнем моря, м (білінійна інтерполяція між центрами клітинок).
    pub fn elevation(&self, p: &LatLon) -> Option<f64> {
        let fx = (p.lon - self.xll) / self.cell_deg - 0.5;
        let fy = (p.lat - self.yll) / self.cell_deg - 0.5;
        // половина клітинки на краях — ще всередині сітки
        if fx < -0.5 || fy < -0.5 || fx > self.ncols as f64 - 0.5 || fy > self.nrows as f64 - 0.5 {
            return None;
        }
        let fx = fx.clamp(0.0, (self.ncols - 1) as f64);
        let fy = fy.clamp(0.0, (self.nrows - 1) as f64);
        let (c0, r0) = (fx.floor() as usize, fy.floor() as usize);
        let (c1, r1) = ((c0 + 1).min(self.ncols - 1), (r0 + 1).min(self.nrows - 1));
        let (tx, ty) = (fx - c0 as f64, fy - r0 as f64);
        let a = self.value(c0, r0)? * (1.0 - tx) + self.value(c1, r0)? * tx;
        let b = self.value(c0, r1)? * (1.0 - tx) + self.value(c1, r1)? * tx;
        Some(a * (1.0 - ty) + b * ty)
    }

    /// Найбільший поздовжній ухил (%) уздовж ламаної з кроком `step_m`.
    pub fn max_grade_pct(&self, line: &[LatLon], step_m: f64) -> Option<f64> {
        let mut samples = Vec::new();
        for w in line.windows(2) {
            let d = w[0].haversine_m(&w[1]);
            let n = (d / step_m).ceil().max(1.0) as usize;
            for k in 0..n {
                let t = k as f64 / n as f64;
                samples.push(LatLon::new(
                    w[0].lat + t * (w[1].lat - w[0].lat),
                    w[0].lon + t * (w[1].lon - w[0].lon),
                ));
            }
        }
        samples.push(*line.last()?);
        let mut best: Option<f64> = None;
        for w in samples.windows(2) {
            let (Some(a), Some(b)) = (self.elevation(&w[0]), self.elevation(&w[1])) else {
                continue;
            };
            let d = w[0].haversine_m(&w[1]);
            if d > 1.0 {
                let g = ((b - a) / d * 100.0).abs();
                best = Some(best.map_or(g, |x: f64| x.max(g)));
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_sample() {
        let t = "ncols 3\nnrows 2\nxllcorner 30.0\nyllcorner 50.0\ncellsize 0.01\nNODATA_value -9999\n110 120 130\n100 110 120\n";
        let d = Dem::parse_asc(t).unwrap();
        // центр південно-західної клітинки
        assert!((d.elevation(&LatLon::new(50.005, 30.005)).unwrap() - 100.0).abs() < 1e-6);
        assert!((d.elevation(&LatLon::new(50.015, 30.025)).unwrap() - 130.0).abs() < 1e-6);
        let mid = d.elevation(&LatLon::new(50.01, 30.01)).unwrap();
        assert!((mid - 110.0).abs() < 1e-9);
        assert!(d.elevation(&LatLon::new(49.0, 30.0)).is_none());
        let g = d
            .max_grade_pct(
                &[LatLon::new(50.005, 30.005), LatLon::new(50.005, 30.025)],
                50.0,
            )
            .unwrap();
        assert!(g > 1.0 && g < 2.0, "{g}");
        assert!(
            Dem::parse_asc("ncols 2\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize 1\n1\n").is_err()
        );
    }
}
