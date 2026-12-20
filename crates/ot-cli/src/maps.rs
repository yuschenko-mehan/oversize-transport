//! `oversize maps …`: завантаження й підготовка справжніх офлайн-карт (OpenStreetMap, Copernicus DEM).
//!
//! Мережа потрібна лише тут, один раз; далі маршрут і навігація працюють без інтернету й без GPS.

use ot_core::{Error, LatLon, Result};
use ot_maps::attribution;
use ot_maps::osm::{import_file, ImportOptions};
use ot_maps::{BBox, DemSet, ElevationModel};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Витяг OpenStreetMap для України (Geofabrik оновлює його щодня).
pub const GEOFABRIK_UKRAINE: &str = "https://download.geofabrik.de/europe/ukraine-latest.osm.pbf";
/// Тайли Copernicus DEM GLO-30 у відкритому сховищі AWS (Registry of Open Data).
pub const COPERNICUS_BASE: &str = "https://copernicus-dem-30m.s3.amazonaws.com";

/// Тека для завантажених карт: `OT_DATA_DIR` або `data/real` (вона в .gitignore).
pub fn default_data_dir() -> PathBuf {
    std::env::var_os("OT_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data/real"))
}

/// Назви й адреси тайлів Copernicus 1°×1°, що покривають ділянку.
pub fn copernicus_tiles(b: &BBox) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for lat in (b.south.floor() as i32)..(b.north.ceil() as i32) {
        for lon in (b.west.floor() as i32)..(b.east.ceil() as i32) {
            let ns = if lat >= 0 { 'N' } else { 'S' };
            let ew = if lon >= 0 { 'E' } else { 'W' };
            let name = format!(
                "Copernicus_DSM_COG_10_{ns}{:02}_00_{ew}{:03}_00_DEM",
                lat.abs(),
                lon.abs()
            );
            out.push((
                format!("{name}.tif"),
                format!("{COPERNICUS_BASE}/{name}/{name}.tif"),
            ));
        }
    }
    out
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    ureq::Agent::config_builder()
        // системне сховище сертифікатів: працює й за корпоративним проксі
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_connect(Some(Duration::from_secs(30)))
        .build()
        .into()
}

/// Завантажує файл у `dest` через тимчасовий `.part`; повертає false, якщо такого файлу на сервері немає.
pub fn download(url: &str, dest: &Path, force: bool) -> Result<bool> {
    if dest.exists() && !force {
        println!("  є: {}", dest.display());
        return Ok(true);
    }
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut resp = match agent().get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404)) => return Ok(false),
        Err(e) => return Err(Error::invalid(format!("завантаження {url}: {e}"))),
    };
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let part = dest.with_extension("part");
    let mut f = std::fs::File::create(&part)?;
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 1 << 20];
    let mut got = 0u64;
    let mut shown = 0u64;
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        got += n as u64;
        if got - shown > 100 << 20 {
            shown = got;
            match total {
                Some(t) => println!("    {} / {} МБ", got >> 20, t >> 20),
                None => println!("    {} МБ", got >> 20),
            }
        }
    }
    f.flush()?;
    if total.is_some_and(|t| t != got) {
        return Err(Error::invalid(format!(
            "завантаження {url} обірвалося: {got} з {} байтів",
            total.unwrap_or(0)
        )));
    }
    std::fs::rename(&part, dest)?;
    println!("  завантажено: {} ({} МБ)", dest.display(), got >> 20);
    Ok(true)
}

pub fn cmd_fetch(area: &BBox, dir: &Path, osm: bool, dem: bool, force: bool) -> Result<()> {
    println!("Ділянка: {area:?}");
    println!("Тека: {}", dir.display());
    if osm {
        println!("OpenStreetMap (Geofabrik, вся Україна; великий файл):");
        download(
            GEOFABRIK_UKRAINE,
            &dir.join("osm/ukraine-latest.osm.pbf"),
            force,
        )?;
    }
    if dem {
        let tiles = copernicus_tiles(area);
        println!("Рельєф Copernicus DEM GLO-30: {} тайлів", tiles.len());
        let mut missing = Vec::new();
        for (name, url) in tiles {
            if !download(&url, &dir.join("dem/copernicus").join(&name), force)? {
                missing.push(name);
            }
        }
        if !missing.is_empty() {
            println!(
                "  на сервері немає (море або не опубліковано): {}",
                missing.join(", ")
            );
        }
        std::fs::write(
            dir.join("dem/copernicus/ATTRIBUTION.md"),
            format!("# Рельєф\n\n{}\n\nЛіцензія: https://spacedata.copernicus.eu/collections/copernicus-digital-elevation-model\n", attribution::COPERNICUS_DEM),
        )?;
    }
    println!(
        "\nДалі: oversize maps import --osm {} --out {}",
        dir.join("osm/ukraine-latest.osm.pbf").display(),
        dir.join("kyiv").display()
    );
    println!("{}", attribution::OSM);
    println!("{}", attribution::COPERNICUS_DEM);
    Ok(())
}

pub fn cmd_import(
    osm: &Path,
    area: &BBox,
    out: &Path,
    classes: Option<&str>,
    region: Option<String>,
    no_regions: bool,
    no_landmarks: bool,
) -> Result<()> {
    let mut o = ImportOptions::new(*area);
    if let Some(c) = classes {
        o.classes = c.split(',').map(|s| s.trim().to_string()).collect();
    }
    o.region = region;
    if no_regions {
        o.admin_level = None;
    }
    o.landmarks = !no_landmarks;
    println!(
        "Імпорт {} (ділянка {area:?}){}…",
        osm.display(),
        if o.admin_level.is_some() {
            ", три проходи файлу: межі областей, їхні лінії, дороги"
        } else {
            ""
        }
    );
    let t = std::time::Instant::now();
    let r = import_file(osm, &o)?;
    let name = osm
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    r.write_dir(out, &name, area)?;
    let s = &r.stats;
    println!(
        "Готово за {:.0} с: {}",
        t.elapsed().as_secs_f64(),
        out.display()
    );
    println!(
        "  доріг: {} відрізків, {:.0} км; мостів {}, з висотою {}, з масою {}",
        s.segments, s.length_km, s.bridges, s.with_maxheight, s.with_maxweight
    );
    println!(
        "  переїздів {}, перетинів з ЛЕП/контактною мережею {}, проїздів під мостами без висоти {}, заборон для вантажівок {}",
        s.rail_crossings, s.wire_crossings, s.under_structures, s.hgv_forbidden
    );
    println!(
        "  орієнтирів для лідара: {}; відкинуто відірваних шматків: {}",
        s.landmarks, s.segments_dropped_small_components
    );
    if !s.regions.is_empty() {
        println!("  області: {}", s.regions.join(", "));
    }
    println!("  {}", attribution::OSM);
    Ok(())
}

/// Рельєф для маршруту: файл або тека тайлів, лише ділянка навколо точок.
pub fn load_dem_for(path: &Path, points: &[LatLon], margin_deg: f64) -> Result<DemSet> {
    let b = BBox::around(points, margin_deg);
    let d = DemSet::load_path(path, b.as_ref())?;
    println!(
        "Рельєф: {} тайл(ів), {:.1} млн клітинок",
        d.tiles.len(),
        d.cells() as f64 / 1e6
    );
    Ok(d)
}

/// Короткий підпис джерела рельєфу для звітів.
pub fn dem_attribution(d: &DemSet) -> Option<&'static str> {
    d.tiles
        .iter()
        .any(|t| t.source.contains("Copernicus"))
        .then_some(attribution::COPERNICUS_DEM)
}

/// Перевірка рельєфу в точках (для швидкої перевірки завантаження).
pub fn cmd_dem_probe(dem: &Path, points: &[LatLon]) -> Result<()> {
    let d = load_dem_for(dem, points, 0.05)?;
    for p in points {
        match d.elevation(p) {
            Some(h) => println!("  {:.5},{:.5}: {h:.1} м", p.lat, p.lon),
            None => println!("  {:.5},{:.5}: немає даних", p.lat, p.lon),
        }
    }
    if let Some(a) = dem_attribution(&d) {
        println!("  {a}");
    }
    Ok(())
}
