//! Пошук змін місцевості після 2021 року за свіжими знімками Sentinel-2.
//!
//! Карта покриву ESA WorldCover знята у 2021 році. Щоб побачити, що змінилося після 2022-го (вирубки,
//! пожежі, вирви й земляні роботи на луках, нова вода, спущені водойми), система порівнює два безхмарні
//! знімки Sentinel-2 L2A одного тайла й одного сезону: «до» (2021, рік карти) і «після» (2024–2025).
//!
//! * Рослинність: індекс NBR = (B8A − B12) / (B8A + B12); падіння dNBR = NBRдо − NBRпісля понад 0,27
//!   (поріг USGS для помірних порушень) у лісі — «ліс зник чи пошкоджений», понад 0,35 на луках, у чагарнику
//!   чи болоті — «рослинність знищено: вирви, земляні роботи, пожежа».
//! * Вода: класифікація сцени SCL = 6 — вода; з'явилася — «нова вода / підтоплення», зникла — «колишня водойма».
//! * Рілля, забудова й голий ґрунт не порівнюються: оранка, жнива й ремонти змінюють їх щосезону.
//! * Хмари, тіні й немає даних хоча б на одному знімку — «невідомо» (0), не «без змін».
//! * Поодинокі клітинки відкидаються: зміна лишається, якщо поруч є щонайменше ще дві такі самі.
//!
//! Результат — один байт на клітинку 20 м у сітці тайла (UTM), GeoTIFF + JSON з датами знімків.
//! Це лише привід перевірити місце: «могло змінитися», а не доказ і не «безпечно».

use crate::raster::{RasterSet, TiffRaster};
use crate::terrain::LandClass;
use crate::utm::Utm;
use ot_core::{Error, LatLon, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Що змінилося. Числа — коди клітинок у файлі.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ChangeKind {
    Unchanged = 1,
    ForestLoss = 10,
    VegetationLoss = 20,
    NewWater = 30,
    WaterGone = 40,
}

impl ChangeKind {
    pub fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            1 => Self::Unchanged,
            10 => Self::ForestLoss,
            20 => Self::VegetationLoss,
            30 => Self::NewWater,
            40 => Self::WaterGone,
            _ => return None,
        })
    }

    pub fn label_uk(self) -> &'static str {
        match self {
            Self::Unchanged => "без помітних змін",
            Self::ForestLoss => "ліс зник чи пошкоджений (вирубка, пожежа, бої)",
            Self::VegetationLoss => "рослинність знищено (вирви, земляні роботи, пожежа)",
            Self::NewWater => "нова вода, підтоплення",
            Self::WaterGone => "колишня водойма (мул, підмиті береги)",
        }
    }

    pub fn is_change(self) -> bool {
        self != Self::Unchanged
    }
}

/// Пороги виявлення (див. опис модуля).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Thresholds {
    pub forest_dnbr: f32,
    pub forest_nbr_before: f32,
    pub veg_dnbr: f32,
    pub veg_nbr_before: f32,
    /// Скільки сусідніх клітинок з тією самою зміною потрібно, щоб зміна лишилася.
    pub min_neighbours: u8,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            forest_dnbr: 0.27,
            forest_nbr_before: 0.3,
            veg_dnbr: 0.35,
            veg_nbr_before: 0.2,
            min_neighbours: 2,
        }
    }
}

/// Один знімок Sentinel-2 L2A: канали B8A, B12 і класифікація SCL (усі 20 м) та масштаб значень.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    /// РРРР-ММ-ДД
    pub date: String,
    pub cloud_pct: Option<f64>,
    #[serde(skip)]
    pub nir: PathBuf,
    #[serde(skip)]
    pub swir2: PathBuf,
    #[serde(skip)]
    pub scl: PathBuf,
    /// Відбиття = значення × scale + offset (для обробки від 2022 року offset = −0,1).
    pub scale: f64,
    pub offset: f64,
    /// Чи офсет перевірено за самими даними (див. [`check_offset`]).
    #[serde(default)]
    pub offset_checked: bool,
}

/// Перевіряє, чи в значеннях справді є зсув +1000 (обробка ESA від 2022 року). Описи сцен у сховищі
/// не завжди збігаються з файлами, а неправильний зсув повністю псує NBR. Без зсуву найтемніші клітинки
/// B12 (вода, тінь лісу) мають значення далеко нижче 1000; зі зсувом — не нижче ~1000.
pub fn check_offset(swir2: &TiffRaster, scl: &TiffRaster, scale: f64) -> Result<f64> {
    let (w, h, ..) = swir2.grid();
    let (cw, ch) = swir2.chunk_size();
    let across = w.div_ceil(cw);
    let total = across * h.div_ceil(ch);
    let mut vals: Vec<f32> = Vec::new();
    // кілька плиток рівномірно по тайлу
    for k in (0..total).step_by((total / 9).max(1)) {
        let s = swir2.chunk_data(k as u32)?;
        let c = scl.chunk_data(k as u32)?;
        for (v, q) in s.iter().zip(c.iter()) {
            if matches!(*q as u8, 4..=7) && *v > 0.0 {
                vals.push(*v);
            }
        }
    }
    if vals.len() < 1000 {
        return Ok(0.0);
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let p1 = vals[vals.len() / 100] as f64;
    // зсув 1000 одиниць = 0,1 відбиття при масштабі 1e-4
    let shift = 1000.0;
    Ok(if p1 >= 0.9 * shift {
        -shift * scale
    } else {
        0.0
    })
}

/// Опис файлу змін (JSON поруч із GeoTIFF).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChangeMeta {
    pub tile: String,
    pub before: Scene,
    pub after: Scene,
    pub thresholds: Thresholds,
    /// Скільки клітинок кожного виду.
    pub counts: BTreeMap<String, u64>,
    pub unknown_cells: u64,
    pub attribution: Vec<String>,
}

impl ChangeMeta {
    pub fn load(path: &Path) -> Result<Self> {
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }
}

/// Класифікація однієї клітинки. `wc` — клас WorldCover 2021.
#[allow(clippy::too_many_arguments)]
pub fn classify(
    wc: Option<LandClass>,
    scl_b: u8,
    scl_a: u8,
    nbr_b: Option<f32>,
    nbr_a: Option<f32>,
    t: &Thresholds,
) -> u8 {
    let valid = |s: u8| matches!(s, 4..=7);
    if !valid(scl_b) || !valid(scl_a) {
        return 0;
    }
    let (wb, wa) = (scl_b == 6, scl_a == 6);
    if wa && !wb && wc != Some(LandClass::Water) {
        return ChangeKind::NewWater as u8;
    }
    if wb && !wa {
        return ChangeKind::WaterGone as u8;
    }
    let (Some(b), Some(a)) = (nbr_b, nbr_a) else {
        return 0;
    };
    let d = b - a;
    match wc {
        Some(LandClass::Tree) if b > t.forest_nbr_before && d > t.forest_dnbr => {
            ChangeKind::ForestLoss as u8
        }
        Some(LandClass::Grass | LandClass::Shrub | LandClass::Wetland | LandClass::Moss)
            if b > t.veg_nbr_before && d > t.veg_dnbr =>
        {
            ChangeKind::VegetationLoss as u8
        }
        _ => ChangeKind::Unchanged as u8,
    }
}

/// Прибирає поодинокі клітинки змін (шум, краї хмар).
pub fn despeckle(grid: &mut [u8], w: usize, h: usize, min_neighbours: u8) {
    let src = grid.to_vec();
    for y in 0..h {
        for x in 0..w {
            let v = src[y * w + x];
            if v <= 1 {
                continue;
            }
            let mut same = 0u8;
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    same += (src[ny as usize * w + nx as usize] == v) as u8;
                }
            }
            if same < min_neighbours {
                grid[y * w + x] = ChangeKind::Unchanged as u8;
            }
        }
    }
}

fn nbr(nir: f32, swir: f32, scale: f64, offset: f64) -> Option<f32> {
    if nir <= 0.0 || swir <= 0.0 {
        return None;
    }
    let n = nir as f64 * scale + offset;
    let s = swir as f64 * scale + offset;
    (n + s > 0.01).then(|| ((n - s) / (n + s)) as f32)
}

/// Порівняти два знімки й записати `out` (GeoTIFF) і `out`.json. Усі файли — одного тайла й сітки 20 м.
pub fn detect(
    tile: &str,
    before: &Scene,
    after: &Scene,
    landcover: &RasterSet,
    out: &Path,
    t: &Thresholds,
) -> Result<ChangeMeta> {
    let files = [
        &before.nir,
        &before.swir2,
        &before.scl,
        &after.nir,
        &after.swir2,
        &after.scl,
    ];
    let rasters: Vec<TiffRaster> = files
        .iter()
        .map(|p| TiffRaster::open(p))
        .collect::<Result<_>>()?;
    let g0 = rasters[0].grid();
    for r in &rasters[1..] {
        if r.grid() != g0 {
            return Err(Error::invalid(format!(
                "{}: інша сітка, ніж у {} — потрібні знімки одного тайла з каналами 20 м",
                r.path.display(),
                rasters[0].path.display()
            )));
        }
    }
    let utm = rasters[0]
        .utm()
        .ok_or_else(|| Error::invalid("знімок Sentinel-2 має бути в метрах UTM"))?;
    let mut before = before.clone();
    let mut after = after.clone();
    before.offset = check_offset(&rasters[1], &rasters[2], before.scale)?;
    after.offset = check_offset(&rasters[4], &rasters[5], after.scale)?;
    before.offset_checked = true;
    after.offset_checked = true;
    let (before, after) = (&before, &after);
    let (w, h, x0, y0, sx, sy) = g0;
    let mut grid = vec![0u8; w * h];
    let (cw, ch) = rasters[0].chunk_size();
    let across = w.div_ceil(cw);
    let down = h.div_ceil(ch);
    for ty in 0..down {
        for tx in 0..across {
            let idx = (ty * across + tx) as u32;
            let chunks: Vec<_> = rasters
                .iter()
                .map(|r| r.chunk_data(idx))
                .collect::<Result<_>>()?;
            let dw = cw.min(w - tx * cw);
            let dh = ch.min(h - ty * ch);
            // клас WorldCover у центрі кожної клітинки
            let mut pts = Vec::with_capacity(dw * dh);
            for yy in 0..dh {
                for xx in 0..dw {
                    let e = x0 + ((tx * cw + xx) as f64 + 0.5) * sx;
                    let n = y0 - ((ty * ch + yy) as f64 + 0.5) * sy;
                    pts.push(utm.inverse(e, n));
                }
            }
            let wc = landcover.values(&pts)?;
            for yy in 0..dh {
                for xx in 0..dw {
                    let k = yy * dw + xx;
                    let v = |i: usize| chunks[i].get(k).copied().unwrap_or(0.0);
                    let code = classify(
                        wc[k].and_then(|c| LandClass::from_code(c as u8)),
                        v(2) as u8,
                        v(5) as u8,
                        nbr(v(0), v(1), before.scale, before.offset),
                        nbr(v(3), v(4), after.scale, after.offset),
                        t,
                    );
                    grid[(ty * ch + yy) * w + tx * cw + xx] = code;
                }
            }
        }
    }
    despeckle(&mut grid, w, h, t.min_neighbours);
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut unknown = 0u64;
    for &c in &grid {
        match ChangeKind::from_code(c) {
            Some(k) => *counts.entry(format!("{k:?}")).or_default() += 1,
            None => unknown += 1,
        }
    }
    write_u8_utm(out, &grid, w, h, x0, y0, sx, sy, utm)?;
    let meta = ChangeMeta {
        tile: tile.to_string(),
        before: before.clone(),
        after: after.clone(),
        thresholds: t.clone(),
        counts,
        unknown_cells: unknown,
        attribution: vec![
            sentinel_attribution(&before.date, &after.date),
            crate::attribution::WORLDCOVER.to_string(),
        ],
    };
    std::fs::write(
        out.with_extension("json"),
        serde_json::to_string_pretty(&meta)?,
    )?;
    Ok(meta)
}

/// Атрибуція Copernicus Sentinel з роками знімків.
pub fn sentinel_attribution(before: &str, after: &str) -> String {
    let y = |d: &str| d.get(..4).unwrap_or(d).to_string();
    let years = if y(before) == y(after) {
        y(after)
    } else {
        format!("{}, {}", y(before), y(after))
    };
    format!("Contains modified Copernicus Sentinel data ({years}), Sentinel-2 L2A (Element 84 / AWS Open Data)")
}

/// Однобайтовий GeoTIFF у метрах UTM (DEFLATE, NoData = 0).
#[allow(clippy::too_many_arguments)]
pub fn write_u8_utm(
    path: &Path,
    data: &[u8],
    w: usize,
    h: usize,
    x0: f64,
    y0: f64,
    sx: f64,
    sy: f64,
    utm: Utm,
) -> Result<()> {
    use tiff::encoder::{colortype::Gray8, compression::DeflateLevel, Compression, TiffEncoder};
    use tiff::tags::Tag;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let werr = |e: tiff::TiffError| Error::invalid(format!("запис {}: {e}", path.display()));
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = TiffEncoder::new(f)
        .map_err(werr)?
        .with_compression(Compression::Deflate(DeflateLevel::Balanced));
    let mut img = enc.new_image::<Gray8>(w as u32, h as u32).map_err(werr)?;
    let e = img.encoder();
    e.write_tag(Tag::ModelPixelScaleTag, &[sx, sy, 0.0][..])
        .map_err(werr)?;
    e.write_tag(Tag::ModelTiepointTag, &[0.0, 0.0, 0.0, x0, y0, 0.0][..])
        .map_err(werr)?;
    let epsg = utm.epsg() as u16;
    let keys: [u16; 16] = [
        1, 1, 0, 3, // заголовок, 3 ключі
        1024, 0, 1, 1, // проєкція
        1025, 0, 1, 1, // точка прив'язки — кут клітинки
        3072, 0, 1, epsg,
    ];
    e.write_tag(Tag::GeoKeyDirectoryTag, &keys[..])
        .map_err(werr)?;
    e.write_tag(Tag::GdalNodata, "0").map_err(werr)?;
    img.write_data(data).map_err(werr)?;
    Ok(())
}

/// Квадрат 100 км сітки MGRS (як у назвах тайлів Sentinel-2, напр. 36UUA) для точки.
pub fn mgrs_square(p: &LatLon) -> String {
    let z = Utm::for_point(p);
    let (e, n) = z.forward(p);
    const BANDS: &[u8] = b"CDEFGHJKLMNPQRSTUVWX";
    let band = BANDS[(((p.lat + 80.0) / 8.0).floor() as usize).min(19)] as char;
    let cols: &[u8] = match (z.zone - 1) % 3 {
        0 => b"ABCDEFGH",
        1 => b"JKLMNPQR",
        _ => b"STUVWXYZ",
    };
    let col = cols[((e / 100_000.0).floor() as usize).clamp(1, 8) - 1] as char;
    const ROWS: &[u8] = b"ABCDEFGHJKLMNPQRSTUV";
    let mut r = ((n / 100_000.0).floor() as usize) % 20;
    if z.zone.is_multiple_of(2) {
        r = (r + 5) % 20;
    }
    format!("{:02}{band}{col}{}", z.zone, ROWS[r] as char)
}

/// Тайли Sentinel-2, що покривають ділянку (з кроком ~10 км, щоб не пропустити жодного квадрата).
pub fn tiles_for(b: &crate::BBox) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    let step = 0.09;
    let mut lat = b.south;
    while lat <= b.north + 1e-9 {
        let mut lon = b.west;
        while lon <= b.east + 1e-9 {
            out.insert(mgrs_square(&LatLon::new(lat, lon)));
            lon += step;
        }
        lat += step;
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mgrs_names_match_sentinel_tiles() {
        assert_eq!(mgrs_square(&LatLon::new(50.45, 30.52)), "36UUA");
        // північніше Києва (Демидів, Ірпінь на півночі) — сусідній квадрат
        assert_eq!(mgrs_square(&LatLon::new(50.72, 30.32)), "36UUB");
        // захід Київщини — інша зона UTM
        assert!(mgrs_square(&LatLon::new(50.3, 29.5)).starts_with("35U"));
        let t = tiles_for(&crate::BBox::KYIV_OBLAST);
        assert!(
            t.contains(&"36UUA".to_string()) && t.len() >= 8 && t.len() <= 20,
            "{t:?}"
        );
    }

    #[test]
    fn classify_rules() {
        let t = Thresholds::default();
        let c = |wc, sb, sa, b: f32, a: f32| classify(Some(wc), sb, sa, Some(b), Some(a), &t);
        // ліс: NBR 0,6 → 0,1
        assert_eq!(
            c(LandClass::Tree, 4, 5, 0.6, 0.1),
            ChangeKind::ForestLoss as u8
        );
        assert_eq!(
            c(LandClass::Tree, 4, 4, 0.6, 0.5),
            ChangeKind::Unchanged as u8
        );
        // луки: потрібне більше падіння (трава в серпні сохне)
        assert_eq!(
            c(LandClass::Grass, 4, 5, 0.5, 0.2),
            ChangeKind::Unchanged as u8
        );
        assert_eq!(
            c(LandClass::Grass, 4, 5, 0.5, 0.05),
            ChangeKind::VegetationLoss as u8
        );
        // рілля не порівнюється: жнива й оранка
        assert_eq!(
            c(LandClass::Crop, 4, 5, 0.7, -0.1),
            ChangeKind::Unchanged as u8
        );
        // вода з'явилася / зникла
        assert_eq!(
            c(LandClass::Grass, 4, 6, 0.5, -0.2),
            ChangeKind::NewWater as u8
        );
        assert_eq!(
            c(LandClass::Water, 6, 5, -0.2, 0.1),
            ChangeKind::WaterGone as u8
        );
        // хмара (9) чи тінь (3) на будь-якому знімку — невідомо
        assert_eq!(c(LandClass::Tree, 9, 4, 0.6, 0.1), 0);
        assert_eq!(c(LandClass::Tree, 4, 3, 0.6, 0.1), 0);
        // офсет обробки від 2022 року: значення 1000 — нульове відбиття
        assert_eq!(nbr(1000.0, 1000.0, 1e-4, -0.1), None);
        let v = nbr(4000.0, 2000.0, 1e-4, -0.1).unwrap();
        assert!((v - 0.5).abs() < 1e-6, "{v}");
    }

    #[test]
    fn real_excerpt_reads_in_degrees() {
        // справжня вирізка 2 × 2 км результату для тайла 36UUA (2021-08-15 → 2025-08-31), у метрах UTM
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let r = TiffRaster::open(&dir.join("s2_changes_36UUA_excerpt.tif")).unwrap();
        let m = ChangeMeta::load(&dir.join("s2_changes_36UUA_excerpt.json")).unwrap();
        assert_eq!(
            (m.before.date.as_str(), m.after.date.as_str()),
            ("2021-08-15", "2025-08-31")
        );
        let b = r.bounds();
        assert!(
            b.south > 50.14 && b.north < 50.19 && b.west > 30.58 && b.east < 30.65,
            "{b:?}"
        );
        let utm = r.utm().unwrap();
        let mut seen = BTreeMap::new();
        for i in 0..100 {
            for j in 0..100 {
                let p = utm.inverse(
                    328_500.0 + (j as f64 + 0.5) * 20.0,
                    5_560_540.0 - (i as f64 + 0.5) * 20.0,
                );
                *seen
                    .entry(r.value(&p).unwrap().map(|v| v as u8))
                    .or_insert(0) += 1;
            }
        }
        // ті самі числа, що й у вирізці: 1397 клітинок знищеної рослинності, решта переважно без змін
        assert_eq!(seen.get(&Some(20)), Some(&1397), "{seen:?}");
        assert_eq!(seen.get(&Some(1)), Some(&8589));
    }

    #[test]
    fn despeckle_and_tiff_roundtrip() {
        let (w, h) = (6, 5);
        let mut g = vec![1u8; w * h];
        g[2 * w + 1] = 10; // поодинока
        for (x, y) in [(3, 1), (4, 1), (3, 2), (4, 2)] {
            g[y * w + x] = 30; // пляма 2×2
        }
        despeckle(&mut g, w, h, 2);
        assert_eq!(g[2 * w + 1], 1);
        assert_eq!(g[w + 3], 30);
        let utm = Utm::from_epsg(32636).unwrap();
        let p = std::env::temp_dir().join(format!("ot_changes_{}.tif", std::process::id()));
        write_u8_utm(&p, &g, w, h, 300_000.0, 5_600_040.0, 20.0, 20.0, utm).unwrap();
        let r = TiffRaster::open(&p).unwrap();
        assert_eq!(r.utm(), Some(utm));
        // центр клітинки (3, 1) у градусах читається назад як 30
        let q = utm.inverse(300_000.0 + 3.5 * 20.0, 5_600_040.0 - 1.5 * 20.0);
        assert_eq!(r.value(&q).unwrap(), Some(30.0));
        let q0 = utm.inverse(300_000.0 + 0.5 * 20.0, 5_600_040.0 - 0.5 * 20.0);
        assert_eq!(r.value(&q0).unwrap(), Some(1.0));
        assert!(r.bounds().contains(&q));
        std::fs::remove_file(&p).ok();
    }
}
