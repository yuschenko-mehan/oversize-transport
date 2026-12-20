//! Читання растрів GeoTIFF у градусах WGS84 (EPSG:4326): тайли Copernicus DEM GLO-30, SRTM,
//! карти покриву ESA WorldCover і води JRC Global Surface Water. Великі файли читаються частинами:
//! розпаковуються лише плитки, що потрапляють у потрібну ділянку.
//!
//! WorldCover і JRC зберігають коди класів з палітрою кольорів (Photometric = RGBPalette). Крейт `tiff`
//! такі файли не відкриває, тому [`PaletteAsGray`] під час читання підміняє Photometric на «сірий»:
//! значення клітинок (коди класів) лишаються ті самі, відкидається лише палітра для показу.

use crate::bbox::BBox;
use crate::dem::Dem;
use ot_core::{Error, Result};
use std::path::Path;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

fn terr(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::invalid(format!("GeoTIFF {}: {e}", path.display()))
}

pub(crate) struct GeoRef {
    pub width: usize,
    pub height: usize,
    /// Лівий верхній кут лівої верхньої клітинки.
    pub x0: f64,
    pub y0: f64,
    pub sx: f64,
    pub sy: f64,
    pub nodata: Option<f64>,
    /// Метри UTM замість градусів (знімки Sentinel-2).
    pub utm: Option<crate::utm::Utm>,
}

impl GeoRef {
    /// Межі в градусах (для UTM — рамка, що охоплює всі кути й середини сторін).
    pub fn bounds_deg(&self) -> BBox {
        let (x1, y1) = (
            self.x0 + self.width as f64 * self.sx,
            self.y0 - self.height as f64 * self.sy,
        );
        match self.utm {
            None => BBox {
                west: self.x0,
                north: self.y0,
                east: x1,
                south: y1,
            },
            Some(z) => {
                let mut b = BBox {
                    south: f64::MAX,
                    west: f64::MAX,
                    north: f64::MIN,
                    east: f64::MIN,
                };
                for i in 0..=8 {
                    let t = i as f64 / 8.0;
                    for (x, y) in [
                        (self.x0 + t * (x1 - self.x0), self.y0),
                        (self.x0 + t * (x1 - self.x0), y1),
                        (self.x0, self.y0 + t * (y1 - self.y0)),
                        (x1, self.y0 + t * (y1 - self.y0)),
                    ] {
                        let p = z.inverse(x, y);
                        b.south = b.south.min(p.lat);
                        b.north = b.north.max(p.lat);
                        b.west = b.west.min(p.lon);
                        b.east = b.east.max(p.lon);
                    }
                }
                b
            }
        }
    }
}

pub(crate) fn georef<R: std::io::Read + std::io::Seek>(
    path: &Path,
    d: &mut Decoder<R>,
) -> Result<GeoRef> {
    let (w, h) = d.dimensions().map_err(|e| terr(path, e))?;
    let scale = d
        .get_tag_f64_vec(Tag::ModelPixelScaleTag)
        .map_err(|_| terr(path, "немає ModelPixelScale — це не GeoTIFF"))?;
    let tie = d
        .get_tag_f64_vec(Tag::ModelTiepointTag)
        .map_err(|_| terr(path, "немає ModelTiepoint — це не GeoTIFF"))?;
    if scale.len() < 2 || tie.len() < 6 {
        return Err(terr(path, "неповна прив'язка"));
    }
    // GeoKeyDirectory: заголовок із 4 чисел, далі записи (ключ, місце, кількість, значення)
    let keys = d
        .get_tag_u16_vec(Tag::GeoKeyDirectoryTag)
        .unwrap_or_default();
    let key = |k: u16| {
        keys.chunks(4)
            .skip(1)
            .find(|e| e.len() == 4 && e[0] == k && e[1] == 0)
            .map(|e| e[3])
    };
    // 1024 GTModelType: 2 — географічні координати; 1 — проєкція (підтримується лише UTM WGS84)
    let mut utm = None;
    if key(1024) == Some(1) {
        let code = key(3072).map(u32::from);
        utm = code.and_then(crate::utm::Utm::from_epsg);
        if utm.is_none() {
            return Err(terr(
                path,
                format!(
                    "координати в проєкції EPSG:{}; потрібні градуси WGS84 або UTM WGS84 (gdalwarp -t_srs EPSG:4326)",
                    code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())
                ),
            ));
        }
    } else if let Some(gcs) = key(2048) {
        if gcs != 4326 && gcs != 32767 {
            return Err(terr(
                path,
                format!("система координат EPSG:{gcs}, потрібна 4326"),
            ));
        }
    }
    let (sx, sy) = (scale[0], scale[1]);
    let (i, j, x, y) = (tie[0], tie[1], tie[3], tie[4]);
    let mut x0 = x - i * sx;
    let mut y0 = y + j * sy;
    // 1025 GTRasterType: 2 — точка прив'язана до центру клітинки (так у Copernicus)
    if key(1025) == Some(2) {
        x0 -= sx / 2.0;
        y0 += sy / 2.0;
    }
    let nodata = d
        .get_tag_ascii_string(Tag::GdalNodata)
        .ok()
        .and_then(|s| s.trim_matches(char::from(0)).trim().parse::<f64>().ok());
    Ok(GeoRef {
        width: w as usize,
        height: h as usize,
        x0,
        y0,
        sx,
        sy,
        nodata,
        utm,
    })
}

pub(crate) type FileDecoder = Decoder<PaletteAsGray<std::io::BufReader<std::fs::File>>>;

pub(crate) fn open(path: &Path) -> Result<FileDecoder> {
    let f = std::fs::File::open(path)?;
    let r = PaletteAsGray::new(std::io::BufReader::new(f)).map_err(|e| terr(path, e))?;
    Decoder::new(r).map_err(|e| terr(path, e))
}

/// Обгортка над файлом TIFF, яка показує палітрове зображення як сіре (Photometric 3 → 1).
/// Байти пікселів не змінюються; змінюються лише два байти тегу в заголовку під час читання.
pub struct PaletteAsGray<R> {
    inner: R,
    pos: u64,
    patch: Option<(u64, [u8; 2])>,
}

impl<R: std::io::Read + std::io::Seek> PaletteAsGray<R> {
    pub fn new(mut inner: R) -> std::io::Result<Self> {
        use std::io::SeekFrom;
        let patch = Self::find_palette_tag(&mut inner).unwrap_or(None);
        inner.seek(SeekFrom::Start(0))?;
        Ok(Self {
            inner,
            pos: 0,
            patch,
        })
    }

    /// Місце значення тегу Photometric (262) у першому IFD, якщо там палітра (3).
    fn find_palette_tag(r: &mut R) -> std::io::Result<Option<(u64, [u8; 2])>> {
        use std::io::SeekFrom;
        let mut h = [0u8; 16];
        r.seek(SeekFrom::Start(0))?;
        r.read_exact(&mut h)?;
        let le = match &h[..2] {
            b"II" => true,
            b"MM" => false,
            _ => return Ok(None),
        };
        let u16_ = |b: &[u8]| {
            if le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        };
        let u32_ = |b: &[u8]| {
            let a = [b[0], b[1], b[2], b[3]];
            if le {
                u32::from_le_bytes(a)
            } else {
                u32::from_be_bytes(a)
            }
        };
        let u64_ = |b: &[u8]| {
            let a = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
            if le {
                u64::from_le_bytes(a)
            } else {
                u64::from_be_bytes(a)
            }
        };
        let big = match u16_(&h[2..4]) {
            42 => false,
            43 => true,
            _ => return Ok(None),
        };
        let ifd = if big {
            u64_(&h[8..16])
        } else {
            u32_(&h[4..8]) as u64
        };
        r.seek(SeekFrom::Start(ifd))?;
        let (count, entry_len, value_at) = if big {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            (u64_(&b), 20u64, 12u64)
        } else {
            let mut b = [0u8; 2];
            r.read_exact(&mut b)?;
            (u16_(&b) as u64, 12u64, 8u64)
        };
        let first = ifd + if big { 8 } else { 2 };
        let mut e = [0u8; 20];
        for i in 0..count.min(4096) {
            let at = first + i * entry_len;
            r.seek(SeekFrom::Start(at))?;
            r.read_exact(&mut e[..entry_len as usize])?;
            let (tag, typ) = (u16_(&e[0..2]), u16_(&e[2..4]));
            if tag == 262 {
                let v = &e[value_at as usize..value_at as usize + 2];
                if typ == 3 && u16_(v) == 3 {
                    let one = if le { [1, 0] } else { [0, 1] };
                    return Ok(Some((at + value_at, one)));
                }
                return Ok(None);
            }
        }
        Ok(None)
    }
}

impl<R: std::io::Read> std::io::Read for PaletteAsGray<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if let Some((at, bytes)) = self.patch {
            for (k, b) in bytes.iter().enumerate() {
                let p = at + k as u64;
                if p >= self.pos && p < self.pos + n as u64 {
                    buf[(p - self.pos) as usize] = *b;
                }
            }
        }
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: std::io::Seek> std::io::Seek for PaletteAsGray<R> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.pos = self.inner.seek(to)?;
        Ok(self.pos)
    }
}

/// Межі файлу без читання висот.
pub fn bounds(path: &Path) -> Result<BBox> {
    let mut d = open(path)?;
    let g = georef(path, &mut d)?;
    Ok(g.bounds_deg())
}

pub(crate) fn to_f32(r: DecodingResult) -> Option<Vec<f32>> {
    Some(match r {
        DecodingResult::F32(v) => v,
        DecodingResult::F64(v) => v.into_iter().map(|x| x as f32).collect(),
        DecodingResult::I16(v) => v.into_iter().map(f32::from).collect(),
        DecodingResult::U16(v) => v.into_iter().map(f32::from).collect(),
        DecodingResult::I32(v) => v.into_iter().map(|x| x as f32).collect(),
        DecodingResult::U8(v) => v.into_iter().map(f32::from).collect(),
        _ => return None,
    })
}

/// Читає перший (найдетальніший) шар GeoTIFF, за потреби лише в межах `bbox`.
pub fn read(path: &Path, bbox: Option<&BBox>) -> Result<Dem> {
    let mut d = open(path)?;
    let g = georef(path, &mut d)?;
    if g.utm.is_some() {
        return Err(terr(
            path,
            "рельєф у метрах UTM; потрібні градуси WGS84 (gdalwarp -t_srs EPSG:4326)",
        ));
    }
    // вікно в клітинках, з запасом в одну клітинку
    let (c0, c1, r0, r1) = match bbox {
        Some(b) => {
            let c0 = ((b.west - g.x0) / g.sx).floor() as i64 - 1;
            let c1 = ((b.east - g.x0) / g.sx).ceil() as i64 + 1;
            let r0 = ((g.y0 - b.north) / g.sy).floor() as i64 - 1;
            let r1 = ((g.y0 - b.south) / g.sy).ceil() as i64 + 1;
            (
                c0.max(0) as usize,
                (c1.max(0) as usize).min(g.width),
                r0.max(0) as usize,
                (r1.max(0) as usize).min(g.height),
            )
        }
        None => (0, g.width, 0, g.height),
    };
    if c0 >= c1 || r0 >= r1 {
        return Err(Error::NotFound(format!(
            "{}: поза потрібною ділянкою",
            path.display()
        )));
    }
    let (ow, oh) = (c1 - c0, r1 - r0);
    let nodata = g.nodata.unwrap_or(-9999.0);
    let mut out = vec![nodata as f32; ow * oh];
    let (cw, ch) = d.chunk_dimensions();
    let (cw, ch) = (cw as usize, ch as usize);
    let across = g.width.div_ceil(cw);
    let down = g.height.div_ceil(ch);
    for ty in (r0 / ch)..down.min(r1.div_ceil(ch)) {
        for tx in (c0 / cw)..across.min(c1.div_ceil(cw)) {
            let idx = (ty * across + tx) as u32;
            let (dw, dh) = d.chunk_data_dimensions(idx);
            let (dw, dh) = (dw as usize, dh as usize);
            let chunk = d.read_chunk(idx).map_err(|e| terr(path, e))?;
            let v = to_f32(chunk).ok_or_else(|| terr(path, "непідтримуваний тип даних"))?;
            // результат має розмір лише корисних даних плитки: dh рядків по dw
            let stride = dw;
            if v.len() < dw * dh {
                return Err(terr(path, "плитка коротша, ніж очікувалось"));
            }
            for yy in 0..dh {
                let gy = ty * ch + yy;
                if gy < r0 || gy >= r1 {
                    continue;
                }
                for xx in 0..dw {
                    let gx = tx * cw + xx;
                    if gx < c0 || gx >= c1 {
                        continue;
                    }
                    out[(gy - r0) * ow + (gx - c0)] = v[yy * stride + xx];
                }
            }
        }
    }
    let top = g.y0 - r0 as f64 * g.sy;
    Ok(Dem {
        ncols: ow,
        nrows: oh,
        xll: g.x0 + c0 as f64 * g.sx,
        yll: top - oh as f64 * g.sy,
        cell_lon: g.sx,
        cell_lat: g.sy,
        nodata,
        data: out,
        source: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dem::ElevationModel;
    use ot_core::LatLon;

    /// Справжня вирізка 96×96 клітинок з тайлу Copernicus DEM GLO-30 N50E030 (правий берег Дніпра в Києві),
    /// записана так само, як оригінал: DEFLATE + предиктор для дійсних чисел, плитки, прив'язка до центру клітинки.
    fn fixture() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/copernicus_kyiv_excerpt.tif")
    }

    #[test]
    fn reads_copernicus_excerpt() {
        let d = read(&fixture(), None).unwrap();
        assert_eq!((d.ncols, d.nrows), (96, 96));
        // клітинка (рядок 10, стовпчик 20): значення з оригінального файлу
        let p = LatLon::new(50.467_222_222, 30.508_333_333);
        assert!((d.elevation(&p).unwrap() - 107.2807).abs() < 1e-3);
        let q = LatLon::new(50.456_111_111, 30.529_166_667);
        assert!((d.elevation(&q).unwrap() - 125.5198).abs() < 1e-3);
        let b = bounds(&fixture()).unwrap();
        assert!((b.west - (30.5 - d.cell_lon / 2.0)).abs() < 1e-9);
        assert!((b.north - (50.47 + d.cell_lat / 2.0)).abs() < 1e-9);
        // на правому березі Дніпра справжні перепади висот: ухили помітні
        let g = d
            .max_grade_pct(
                &[LatLon::new(50.465, 30.505), LatLon::new(50.44, 30.535)],
                30.0,
            )
            .unwrap();
        assert!(g > 2.0, "{g}");
    }

    #[test]
    fn cropped_read_matches_full() {
        let full = read(&fixture(), None).unwrap();
        let bb = BBox {
            south: 50.445,
            west: 30.52,
            north: 50.455,
            east: 30.53,
        };
        let part = read(&fixture(), Some(&bb)).unwrap();
        assert!(part.ncols < full.ncols && part.nrows < full.nrows);
        for (la, lo) in [(50.45, 30.525), (50.4461, 30.5213), (50.4539, 30.5288)] {
            let p = LatLon::new(la, lo);
            assert!((part.elevation(&p).unwrap() - full.elevation(&p).unwrap()).abs() < 1e-4);
        }
        let away = BBox {
            south: 40.0,
            west: 20.0,
            north: 41.0,
            east: 21.0,
        };
        assert!(matches!(
            read(&fixture(), Some(&away)),
            Err(Error::NotFound(_))
        ));
    }

    /// Повний тайл (≈30–40 МБ): `OT_TEST_COPERNICUS_TILE=/шлях/до/N50E030.tif cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn full_copernicus_tile() {
        let Ok(p) = std::env::var("OT_TEST_COPERNICUS_TILE") else {
            return;
        };
        let d = read(Path::new(&p), None).unwrap();
        let small = read(&fixture(), None).unwrap();
        let q = LatLon::new(50.456_111_111, 30.529_166_667);
        assert!((d.elevation(&q).unwrap() - small.elevation(&q).unwrap()).abs() < 1e-3);
    }
}
