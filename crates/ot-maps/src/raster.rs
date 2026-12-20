//! Великі растри (карти покриву, води), які не вміщаються в пам'ять повністю.
//!
//! Один тайл ESA WorldCover — 36 000 × 36 000 клітинок (3° × 3° по 10 м), уся Київщина — понад мільярд.
//! Тому [`TiffRaster`] нічого не читає наперед: плитки GeoTIFF розпаковуються, коли в них потрапляє
//! запитана точка, і тримаються в невеликому кеші. [`RasterSet::values`] групує багато точок за плитками,
//! щоб кожну плитку розпакувати один раз (так перевіряються узбіччя всіх доріг області).

use crate::bbox::BBox;
use crate::dem::Dem;
use crate::geotiff::{self, FileDecoder, GeoRef};
use ot_core::{Error, LatLon, Result};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Скільки клітинок розпакованих плиток тримати в кеші на один файл (≈ 64 МБ).
const CACHE_CELLS: usize = 16 << 20;

struct ChunkCache {
    map: HashMap<u32, Arc<Vec<f32>>>,
    order: VecDeque<u32>,
    max: usize,
}

/// GeoTIFF у градусах WGS84, що читається плитками на вимогу.
pub struct TiffRaster {
    pub path: PathBuf,
    g: GeoRef,
    chunk_w: usize,
    chunk_h: usize,
    across: usize,
    decoder: Mutex<FileDecoder>,
    cache: Mutex<ChunkCache>,
}

impl std::fmt::Debug for TiffRaster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TiffRaster")
            .field("path", &self.path)
            .field("size", &(self.g.width, self.g.height))
            .finish()
    }
}

impl TiffRaster {
    pub fn open(path: &Path) -> Result<Self> {
        let mut d = geotiff::open(path)?;
        let g = geotiff::georef(path, &mut d)?;
        let (cw, ch) = d.chunk_dimensions();
        let (cw, ch) = (cw.max(1) as usize, ch.max(1) as usize);
        Ok(Self {
            path: path.to_path_buf(),
            across: g.width.div_ceil(cw),
            chunk_w: cw,
            chunk_h: ch,
            g,
            decoder: Mutex::new(d),
            cache: Mutex::new(ChunkCache {
                map: HashMap::new(),
                order: VecDeque::new(),
                max: (CACHE_CELLS / (cw * ch)).max(4),
            }),
        })
    }

    pub fn bounds(&self) -> BBox {
        self.g.bounds_deg()
    }

    /// Розмір клітинки в метрах (приблизно, по широті).
    pub fn cell_m(&self) -> f64 {
        match self.g.utm {
            Some(_) => self.g.sy,
            None => self.g.sy * 111_320.0,
        }
    }

    /// Проєкція файлу (якщо він у метрах UTM).
    pub fn utm(&self) -> Option<crate::utm::Utm> {
        self.g.utm
    }

    /// Клітинка (стовпчик, рядок), у яку потрапляє точка.
    fn cell(&self, p: &LatLon) -> Option<(usize, usize)> {
        let (x, y) = match self.g.utm {
            Some(z) => z.forward(p),
            None => (p.lon, p.lat),
        };
        let c = ((x - self.g.x0) / self.g.sx).floor();
        let r = ((self.g.y0 - y) / self.g.sy).floor();
        if c < 0.0 || r < 0.0 || c >= self.g.width as f64 || r >= self.g.height as f64 {
            return None;
        }
        Some((c as usize, r as usize))
    }

    fn chunk(&self, idx: u32) -> Result<Arc<Vec<f32>>> {
        if let Some(v) = self.cache.lock().expect("кеш").map.get(&idx) {
            return Ok(v.clone());
        }
        let v = {
            let mut d = self.decoder.lock().expect("файл");
            let raw = d
                .read_chunk(idx)
                .map_err(|e| Error::invalid(format!("GeoTIFF {}: {e}", self.path.display())))?;
            geotiff::to_f32(raw).ok_or_else(|| {
                Error::invalid(format!(
                    "GeoTIFF {}: непідтримуваний тип даних",
                    self.path.display()
                ))
            })?
        };
        let v = Arc::new(v);
        let mut c = self.cache.lock().expect("кеш");
        if c.map.len() >= c.max {
            if let Some(old) = c.order.pop_front() {
                c.map.remove(&old);
            }
        }
        c.order.push_back(idx);
        c.map.insert(idx, v.clone());
        Ok(v)
    }

    fn lookup(&self, col: usize, row: usize, data: &[f32]) -> Option<f32> {
        // плитка повертається розміром лише корисних даних (на краю файлу вона вужча)
        let tx = col / self.chunk_w;
        let dw = self.chunk_w.min(self.g.width - tx * self.chunk_w);
        let v = *data.get((row % self.chunk_h) * dw + col % self.chunk_w)?;
        let nodata = self.g.nodata.map(|n| n as f32);
        (v.is_finite() && Some(v) != nodata).then_some(v)
    }

    fn chunk_index(&self, col: usize, row: usize) -> u32 {
        ((row / self.chunk_h) * self.across + col / self.chunk_w) as u32
    }

    /// Сітка файлу: ширина, висота, лівий верхній кут, розмір клітинки.
    pub fn grid(&self) -> (usize, usize, f64, f64, f64, f64) {
        (
            self.g.width,
            self.g.height,
            self.g.x0,
            self.g.y0,
            self.g.sx,
            self.g.sy,
        )
    }

    /// Розмір внутрішньої плитки файлу.
    pub fn chunk_size(&self) -> (usize, usize) {
        (self.chunk_w, self.chunk_h)
    }

    /// Розпакована плитка (рядками, шириною корисних даних).
    pub fn chunk_data(&self, idx: u32) -> Result<Arc<Vec<f32>>> {
        self.chunk(idx)
    }

    /// Значення клітинки, в яку потрапляє точка (без інтерполяції: це коди класів).
    pub fn value(&self, p: &LatLon) -> Result<Option<f32>> {
        let Some((c, r)) = self.cell(p) else {
            return Ok(None);
        };
        let data = self.chunk(self.chunk_index(c, r))?;
        Ok(self.lookup(c, r, &data))
    }

    /// Значення в багатьох точках; кожна плитка розпаковується один раз.
    pub fn values(&self, pts: &[LatLon]) -> Result<Vec<Option<f32>>> {
        let mut out = vec![None; pts.len()];
        let mut by_chunk: HashMap<u32, Vec<(usize, usize, usize)>> = HashMap::new();
        for (i, p) in pts.iter().enumerate() {
            if let Some((c, r)) = self.cell(p) {
                by_chunk
                    .entry(self.chunk_index(c, r))
                    .or_default()
                    .push((i, c, r));
            }
        }
        let mut keys: Vec<u32> = by_chunk.keys().copied().collect();
        keys.sort_unstable();
        for k in keys {
            let data = self.chunk(k)?;
            for &(i, c, r) in &by_chunk[&k] {
                out[i] = self.lookup(c, r, &data);
            }
        }
        Ok(out)
    }
}

/// Джерело растра: великий GeoTIFF (читається плитками) або невелика сітка в пам'яті (`.asc`).
#[derive(Debug)]
pub enum RasterSource {
    Tiff(Box<TiffRaster>),
    Grid(Dem),
}

impl RasterSource {
    pub fn bounds(&self) -> BBox {
        match self {
            RasterSource::Tiff(t) => t.bounds(),
            RasterSource::Grid(g) => g.bounds(),
        }
    }

    /// Розмір клітинки в метрах (приблизно, по широті).
    pub fn cell_m(&self) -> f64 {
        match self {
            RasterSource::Tiff(t) => t.cell_m(),
            RasterSource::Grid(g) => g.cell_lat * 111_320.0,
        }
    }

    pub fn name(&self) -> String {
        match self {
            RasterSource::Tiff(t) => t
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            RasterSource::Grid(g) => g.source.clone(),
        }
    }
}

/// Набір растрових тайлів одного шару (наприклад, тайли WorldCover 3° × 3° для області).
#[derive(Debug, Default)]
pub struct RasterSet {
    pub sources: Vec<RasterSource>,
}

pub(crate) fn raster_ext(p: &Path) -> Option<&'static str> {
    let e = p.extension()?.to_str()?.to_ascii_lowercase();
    match e.as_str() {
        "tif" | "tiff" => Some("tif"),
        "asc" => Some("asc"),
        _ => None,
    }
}

impl RasterSet {
    /// Файли `.tif`/`.asc` з теки, у назві яких є `name_contains` (якщо задано) і які перетинають `bbox`.
    pub fn load_dir(dir: &Path, name_contains: Option<&str>, bbox: Option<&BBox>) -> Result<Self> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| raster_ext(p).is_some())
            .filter(|p| {
                name_contains.is_none_or(|n| {
                    p.file_name()
                        .is_some_and(|f| f.to_string_lossy().to_lowercase().contains(n))
                })
            })
            .collect();
        files.sort();
        let mut sources = Vec::new();
        for f in files {
            let s = Self::open_file(&f)?;
            if bbox.is_none_or(|b| s.bounds().intersects(b)) {
                sources.push(s);
            }
        }
        Ok(Self { sources })
    }

    pub fn open_file(f: &Path) -> Result<RasterSource> {
        Ok(match raster_ext(f) {
            Some("tif") => RasterSource::Tiff(Box::new(TiffRaster::open(f)?)),
            _ => RasterSource::Grid(Dem::load(f)?),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn bounds(&self) -> Option<BBox> {
        self.sources.iter().map(|s| s.bounds()).reduce(|a, b| BBox {
            south: a.south.min(b.south),
            west: a.west.min(b.west),
            north: a.north.max(b.north),
            east: a.east.max(b.east),
        })
    }

    pub fn names(&self) -> Vec<String> {
        self.sources.iter().map(|s| s.name()).collect()
    }

    /// Найменший розмір клітинки серед тайлів, м.
    pub fn cell_m(&self) -> Option<f64> {
        self.sources.iter().map(|s| s.cell_m()).reduce(f64::min)
    }

    pub fn value(&self, p: &LatLon) -> Result<Option<f32>> {
        for s in &self.sources {
            if !s.bounds().contains(p) {
                continue;
            }
            let v = match s {
                RasterSource::Tiff(t) => t.value(p)?,
                RasterSource::Grid(g) => g.value_nearest(p).map(|v| v as f32),
            };
            if v.is_some() {
                return Ok(v);
            }
        }
        Ok(None)
    }

    pub fn values(&self, pts: &[LatLon]) -> Result<Vec<Option<f32>>> {
        Ok(self
            .values_src(pts)?
            .into_iter()
            .map(|v| v.map(|(x, _)| x))
            .collect())
    }

    /// Значення й номер тайла, з якого воно взяте (щоб знати дату знімка цього тайла).
    pub fn values_src(&self, pts: &[LatLon]) -> Result<Vec<Option<(f32, usize)>>> {
        let mut out: Vec<Option<(f32, usize)>> = vec![None; pts.len()];
        for (si, s) in self.sources.iter().enumerate() {
            let b = s.bounds();
            let idx: Vec<usize> = (0..pts.len())
                .filter(|&i| out[i].is_none() && b.contains(&pts[i]))
                .collect();
            if idx.is_empty() {
                continue;
            }
            match s {
                RasterSource::Tiff(t) => {
                    let sub: Vec<LatLon> = idx.iter().map(|&i| pts[i]).collect();
                    for (k, v) in t.values(&sub)?.into_iter().enumerate() {
                        out[idx[k]] = v.map(|x| (x, si));
                    }
                }
                RasterSource::Grid(g) => {
                    for i in idx {
                        out[i] = g.value_nearest(&pts[i]).map(|v| (v as f32, si));
                    }
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    #[test]
    fn palette_tiff_reads_class_codes() {
        // справжня вирізка ESA WorldCover (заплава Ірпеня): палітра, DEFLATE, плитки 128 × 128
        let t = TiffRaster::open(&fixture("worldcover_irpin_excerpt.tif")).unwrap();
        let b = t.bounds();
        assert!((b.west - 30.22).abs() < 1e-9 && (b.north - 50.44).abs() < 1e-9);
        assert!((b.south - 50.42).abs() < 1e-6 && (b.east - 30.25).abs() < 1e-6);
        let mut seen = std::collections::BTreeSet::new();
        let mut pts = Vec::new();
        for i in 0..60 {
            for j in 0..90 {
                pts.push(LatLon::new(
                    50.4201 + i as f64 * 0.000_33,
                    30.2201 + j as f64 * 0.000_33,
                ));
            }
        }
        let vals = t.values(&pts).unwrap();
        for (p, v) in pts.iter().zip(&vals) {
            let v = v.unwrap() as u8;
            seen.insert(v);
            // поодинці — те саме, що й групою
            if p.lat < 50.4205 {
                assert_eq!(t.value(p).unwrap().map(|x| x as u8), Some(v));
            }
        }
        // ліс, луки, рілля, забудова, вода, болото
        for c in [10u8, 30, 40, 50, 80, 90] {
            assert!(seen.contains(&c), "{seen:?}");
        }
        assert!(seen.iter().all(|c| c % 10 == 0 || *c == 95));
        assert_eq!(t.value(&LatLon::new(51.0, 30.23)).unwrap(), None);
    }

    #[test]
    fn set_mixes_tiff_and_grid() {
        let dir = std::env::temp_dir().join(format!("ot_raster_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(
            fixture("worldcover_irpin_excerpt.tif"),
            dir.join("worldcover_a.tif"),
        )
        .unwrap();
        // сітка правіше від тайлу
        std::fs::write(
            dir.join("worldcover_b.asc"),
            "ncols 2\nnrows 2\nxllcorner 30.25\nyllcorner 50.42\ncellsize 0.01\nNODATA_value 0\n40 40\n80 0\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("other.asc"),
            "ncols 1\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize 1\n5\n",
        )
        .unwrap();
        let s = RasterSet::load_dir(&dir, Some("worldcover"), None).unwrap();
        assert_eq!(s.sources.len(), 2);
        let v = s
            .values(&[
                LatLon::new(50.425, 30.255),
                LatLon::new(50.435, 30.255),
                LatLon::new(50.425, 30.265),
                LatLon::new(10.0, 10.0),
            ])
            .unwrap();
        assert_eq!(v[0], Some(80.0));
        assert_eq!(v[1], Some(40.0));
        assert_eq!(v[2], None, "нуль — немає даних");
        assert_eq!(v[3], None);
        assert!(s.cell_m().unwrap() < 10.0);
        let far = BBox {
            south: 10.0,
            west: 10.0,
            north: 11.0,
            east: 11.0,
        };
        assert!(RasterSet::load_dir(&dir, Some("worldcover"), Some(&far))
            .unwrap()
            .is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
