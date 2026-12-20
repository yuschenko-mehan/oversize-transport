//! Читання рельєфу з GeoTIFF у градусах WGS84 (EPSG:4326): тайли Copernicus DEM GLO-30,
//! SRTM і будь-які DEM після `gdal_translate -of GTiff`. Великі файли читаються частинами:
//! розпаковуються лише плитки, що потрапляють у потрібну ділянку.

use crate::bbox::BBox;
use crate::dem::Dem;
use ot_core::{Error, Result};
use std::path::Path;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

fn terr(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::invalid(format!("GeoTIFF {}: {e}", path.display()))
}

struct GeoRef {
    width: usize,
    height: usize,
    /// Лівий верхній кут лівої верхньої клітинки.
    x0: f64,
    y0: f64,
    sx: f64,
    sy: f64,
    nodata: Option<f64>,
}

fn georef<R: std::io::Read + std::io::Seek>(path: &Path, d: &mut Decoder<R>) -> Result<GeoRef> {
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
    // 1024 GTModelType: 2 — географічні координати; 1 — проєкція (не підтримується)
    if key(1024) == Some(1) {
        return Err(terr(
            path,
            "координати в проєкції; потрібні градуси WGS84 (gdalwarp -t_srs EPSG:4326)",
        ));
    }
    if let Some(gcs) = key(2048) {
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
    })
}

fn open(path: &Path) -> Result<Decoder<std::io::BufReader<std::fs::File>>> {
    let f = std::fs::File::open(path)?;
    Decoder::new(std::io::BufReader::new(f)).map_err(|e| terr(path, e))
}

/// Межі файлу без читання висот.
pub fn bounds(path: &Path) -> Result<BBox> {
    let mut d = open(path)?;
    let g = georef(path, &mut d)?;
    Ok(BBox {
        west: g.x0,
        north: g.y0,
        east: g.x0 + g.width as f64 * g.sx,
        south: g.y0 - g.height as f64 * g.sy,
    })
}

fn to_f32(r: DecodingResult) -> Option<Vec<f32>> {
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
