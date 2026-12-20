//! Цифрова модель рельєфу (DEM) з координатами в градусах WGS84.
//!
//! Формати: ESRI ASCII Grid (`.asc`) і GeoTIFF (`.tif`, зокрема тайли Copernicus DEM GLO-30
//! і SRTM після `gdal_translate`). Кілька тайлів поєднує [`DemSet`].

use crate::bbox::BBox;
use ot_core::{Error, LatLon, Result};
use std::path::{Path, PathBuf};

/// Будь-яка модель рельєфу: один тайл, набір тайлів чи функція.
pub trait ElevationModel: Send + Sync {
    /// Висота над рівнем моря, м.
    fn elevation(&self, p: &LatLon) -> Option<f64>;

    /// Модель поверхні (DSM) з будинками й деревами, як Copernicus DEM: ухили з неї орієнтовні —
    /// край лісу чи забудови дає «стрибок» висоти на кілька метрів.
    fn is_surface_model(&self) -> bool {
        false
    }

    /// Найбільший поздовжній ухил (%) уздовж ламаної з кроком `step_m`.
    fn max_grade_pct(&self, line: &[LatLon], step_m: f64) -> Option<f64> {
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

#[derive(Clone, Debug)]
pub struct Dem {
    pub ncols: usize,
    pub nrows: usize,
    /// Південно-західний кут сітки (край клітинки, не центр).
    pub xll: f64,
    pub yll: f64,
    /// Розмір клітинки по довготі й широті, градуси (у Copernicus вище 50° пн. ш. вони різні).
    pub cell_lon: f64,
    pub cell_lat: f64,
    pub nodata: f64,
    /// Рядки з півночі на південь, як у файлі.
    pub data: Vec<f32>,
    /// Звідки дані (для атрибуції у звітах).
    pub source: String,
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
        // GDAL пише dx/dy замість cellsize, якщо клітинки не квадратні
        let (cx, cy) = match header.get("cellsize") {
            Some(c) => (*c, *c),
            None => (get("dx")?, get("dy")?),
        };
        let (xll, yll) = match (header.get("xllcorner"), header.get("xllcenter")) {
            (Some(x), _) => (*x, get("yllcorner")?),
            (None, Some(x)) => (x - cx / 2.0, get("yllcenter")? - cy / 2.0),
            _ => return Err(Error::invalid("DEM: немає xllcorner")),
        };
        let nodata = header.get("nodata_value").copied().unwrap_or(-9999.0);
        let data: Vec<f32> = lines
            .flat_map(|l| l.split_whitespace())
            .map(|v| {
                v.parse::<f32>()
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
            cell_lon: cx,
            cell_lat: cy,
            nodata,
            data,
            source: String::new(),
        })
    }

    /// ESRI ASCII Grid (для невеликих вирізок; великі тайли краще лишати в GeoTIFF).
    pub fn to_asc(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        writeln!(s, "ncols {}\nnrows {}", self.ncols, self.nrows).ok();
        writeln!(s, "xllcorner {:.10}\nyllcorner {:.10}", self.xll, self.yll).ok();
        if (self.cell_lon - self.cell_lat).abs() < 1e-12 {
            writeln!(s, "cellsize {:.12}", self.cell_lon).ok();
        } else {
            writeln!(s, "dx {:.12}\ndy {:.12}", self.cell_lon, self.cell_lat).ok();
        }
        writeln!(s, "NODATA_value {}", self.nodata).ok();
        for row in self.data.chunks(self.ncols) {
            let line: Vec<String> = row.iter().map(|v| format!("{v:.1}")).collect();
            writeln!(s, "{}", line.join(" ")).ok();
        }
        s
    }

    /// Завантаження за розширенням: `.tif`/`.tiff` — GeoTIFF, решта — ESRI ASCII Grid.
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_cropped(path, None)
    }

    /// Те саме, але лише частина в межах `bbox` (для великих тайлів).
    pub fn load_cropped(path: &Path, bbox: Option<&BBox>) -> Result<Self> {
        let mut d = if is_tiff(path) {
            crate::geotiff::read(path, bbox)?
        } else {
            let d = Self::parse_asc(&std::fs::read_to_string(path)?)?;
            match bbox {
                Some(b) => d
                    .crop(b)
                    .ok_or_else(|| Error::NotFound(format!("{}: поза межами", path.display())))?,
                None => d,
            }
        };
        if d.source.is_empty() {
            d.source = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        Ok(d)
    }

    /// Межі сітки (по краях клітинок).
    pub fn bounds(&self) -> BBox {
        BBox {
            south: self.yll,
            west: self.xll,
            north: self.yll + self.nrows as f64 * self.cell_lat,
            east: self.xll + self.ncols as f64 * self.cell_lon,
        }
    }

    /// Вирізка в межах `b` (з запасом в одну клітинку); `None`, якщо не перетинаються.
    pub fn crop(&self, b: &BBox) -> Option<Dem> {
        let top = self.yll + self.nrows as f64 * self.cell_lat;
        let c0 = ((b.west - self.xll) / self.cell_lon).floor() as i64 - 1;
        let c1 = ((b.east - self.xll) / self.cell_lon).ceil() as i64 + 1;
        let r0 = ((top - b.north) / self.cell_lat).floor() as i64 - 1;
        let r1 = ((top - b.south) / self.cell_lat).ceil() as i64 + 1;
        let (c0, c1) = (c0.max(0) as usize, (c1.max(0) as usize).min(self.ncols));
        let (r0, r1) = (r0.max(0) as usize, (r1.max(0) as usize).min(self.nrows));
        if c0 >= c1 || r0 >= r1 {
            return None;
        }
        let mut data = Vec::with_capacity((c1 - c0) * (r1 - r0));
        for r in r0..r1 {
            data.extend_from_slice(&self.data[r * self.ncols + c0..r * self.ncols + c1]);
        }
        Some(Dem {
            ncols: c1 - c0,
            nrows: r1 - r0,
            xll: self.xll + c0 as f64 * self.cell_lon,
            yll: top - r1 as f64 * self.cell_lat,
            cell_lon: self.cell_lon,
            cell_lat: self.cell_lat,
            nodata: self.nodata,
            data,
            source: self.source.clone(),
        })
    }

    /// Значення клітинки, в яку потрапляє точка, без інтерполяції (для карт класів, як покрив землі).
    pub fn value_nearest(&self, p: &LatLon) -> Option<f64> {
        let fx = ((p.lon - self.xll) / self.cell_lon).floor();
        let fy = ((p.lat - self.yll) / self.cell_lat).floor();
        if fx < 0.0 || fy < 0.0 || fx >= self.ncols as f64 || fy >= self.nrows as f64 {
            return None;
        }
        self.value(fx as usize, fy as usize)
    }

    fn value(&self, col: usize, row_from_south: usize) -> Option<f64> {
        let row = self.nrows - 1 - row_from_south;
        let v = self.data[row * self.ncols + col] as f64;
        (v != self.nodata && v.is_finite()).then_some(v)
    }
}

impl ElevationModel for Dem {
    fn is_surface_model(&self) -> bool {
        let s = self.source.to_ascii_lowercase();
        s.contains("copernicus") || s.contains("dsm")
    }

    /// Білінійна інтерполяція між центрами клітинок.
    fn elevation(&self, p: &LatLon) -> Option<f64> {
        let fx = (p.lon - self.xll) / self.cell_lon - 0.5;
        let fy = (p.lat - self.yll) / self.cell_lat - 0.5;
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
}

fn is_tiff(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff"))
}

/// Кілька тайлів рельєфу (наприклад, тайли Copernicus 1°×1° для області).
#[derive(Clone, Debug, Default)]
pub struct DemSet {
    pub tiles: Vec<Dem>,
}

impl DemSet {
    /// Усі `.tif`, `.tiff` і `.asc` з теки, що перетинають `bbox`; кожен обрізається до `bbox`.
    pub fn load_dir(dir: &Path, bbox: Option<&BBox>) -> Result<Self> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                is_tiff(p)
                    || p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("asc"))
            })
            .collect();
        files.sort();
        let mut tiles = Vec::new();
        for f in files {
            if let (Some(b), true) = (bbox, is_tiff(&f)) {
                // спершу лише заголовок: чи взагалі перетинається
                match crate::geotiff::bounds(&f) {
                    Ok(tb) if !tb.intersects(b) => continue,
                    Err(e) => return Err(Error::invalid(format!("{}: {e}", f.display()))),
                    _ => {}
                }
            }
            match Dem::load_cropped(&f, bbox) {
                Ok(d) => tiles.push(d),
                Err(Error::NotFound(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        if tiles.is_empty() {
            return Err(Error::NotFound(format!(
                "у теці {} немає рельєфу для потрібної ділянки",
                dir.display()
            )));
        }
        Ok(Self { tiles })
    }

    /// Файл або тека.
    pub fn load_path(path: &Path, bbox: Option<&BBox>) -> Result<Self> {
        if path.is_dir() {
            Self::load_dir(path, bbox)
        } else {
            Ok(Self {
                tiles: vec![Dem::load_cropped(path, bbox)?],
            })
        }
    }

    /// Скільки значень висоти завантажено (для оцінки пам'яті).
    pub fn cells(&self) -> usize {
        self.tiles.iter().map(|t| t.data.len()).sum()
    }
}

impl ElevationModel for DemSet {
    fn is_surface_model(&self) -> bool {
        self.tiles.iter().any(|t| t.is_surface_model())
    }

    fn elevation(&self, p: &LatLon) -> Option<f64> {
        self.tiles.iter().find_map(|t| t.elevation(p))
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

    #[test]
    fn crop_roundtrip_and_set() {
        let t = "ncols 4\nnrows 3\nxllcorner 30.0\nyllcorner 50.0\ndx 0.02\ndy 0.01\nNODATA_value -9999\n1 2 3 4\n5 6 7 8\n9 10 11 12\n";
        let d = Dem::parse_asc(t).unwrap();
        assert_eq!((d.cell_lon, d.cell_lat), (0.02, 0.01));
        let back = Dem::parse_asc(&d.to_asc()).unwrap();
        assert_eq!(back.data, d.data);
        let p = LatLon::new(50.015, 30.05);
        let near = |a: Option<f64>, b: Option<f64>| (a.unwrap() - b.unwrap()).abs() < 1e-6;
        assert!(near(back.elevation(&p), d.elevation(&p)));
        // вирізка зберігає висоти в тих самих точках
        let c = d
            .crop(&BBox {
                south: 50.012,
                west: 30.041,
                north: 50.018,
                east: 30.059,
            })
            .unwrap();
        assert!(c.ncols <= d.ncols && c.nrows <= d.nrows);
        assert!(near(c.elevation(&p), d.elevation(&p)));
        assert!(d
            .crop(&BBox {
                south: 10.0,
                west: 10.0,
                north: 11.0,
                east: 11.0
            })
            .is_none());
        let q = LatLon::new(50.005, 30.01);
        let set = DemSet {
            tiles: vec![c, d.clone()],
        };
        assert!(near(set.elevation(&q), d.elevation(&q)));
    }
}
