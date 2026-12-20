//! `oversize maps …`: завантаження й підготовка справжніх офлайн-карт (OpenStreetMap, Copernicus DEM,
//! супутникові карти покриву ESA WorldCover і води JRC Global Surface Water).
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

/// Карта покриву ESA WorldCover 10 m 2021 v200 у відкритому сховищі AWS (тайли 3° × 3°, CC BY 4.0).
pub const WORLDCOVER_BASE: &str =
    "https://esa-worldcover.s3.eu-central-1.amazonaws.com/v200/2021/map";
/// JRC Global Surface Water v1.4 (тайли 10° × 10°, 30 м).
pub const GSW_BASE: &str = "https://storage.googleapis.com/global-surface-water/downloads2021";

/// Назви й адреси тайлів WorldCover, що покривають ділянку.
pub fn worldcover_tiles(b: &BBox) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let step = |v: f64| (v / 3.0).floor() as i32 * 3;
    let mut lat = step(b.south);
    while (lat as f64) < b.north {
        let mut lon = step(b.west);
        while (lon as f64) < b.east {
            let name = format!(
                "ESA_WorldCover_10m_2021_v200_{}{:02}{}{:03}_Map.tif",
                if lat >= 0 { 'N' } else { 'S' },
                lat.abs(),
                if lon >= 0 { 'E' } else { 'W' },
                lon.abs()
            );
            out.push((name.clone(), format!("{WORLDCOVER_BASE}/{name}")));
            lon += 3;
        }
        lat += 3;
    }
    out
}

/// Назви й адреси тайлів JRC GSW (`layer`: occurrence або seasonality). Назва тайлу — його верхній лівий кут.
pub fn gsw_tiles(b: &BBox, layer: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lat = (b.south / 10.0).floor() as i32 * 10;
    while (lat as f64) < b.north {
        let top = lat + 10;
        let mut lon = (b.west / 10.0).floor() as i32 * 10;
        while (lon as f64) < b.east {
            let name = format!(
                "{layer}_{}{}_{}{}v1_4_2021.tif",
                lon.abs(),
                if lon >= 0 { 'E' } else { 'W' },
                top.abs(),
                if top >= 0 { 'N' } else { 'S' }
            );
            out.push((name.clone(), format!("{GSW_BASE}/{layer}/{name}")));
            lon += 10;
        }
        lat += 10;
    }
    out
}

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

pub fn cmd_fetch(
    area: &BBox,
    dir: &Path,
    osm: bool,
    dem: bool,
    satellite: bool,
    force: bool,
) -> Result<()> {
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
    if satellite {
        let tiles = worldcover_tiles(area);
        println!(
            "Покрив землі ESA WorldCover 10 м (2021): {} тайлів по ≈70 МБ",
            tiles.len()
        );
        for (name, url) in tiles {
            if !download(&url, &dir.join("landcover").join(&name), force)? {
                println!("  на сервері немає: {name}");
            }
        }
        std::fs::write(
            dir.join("landcover/ATTRIBUTION.md"),
            format!(
                "# Покрив землі\n\n{}\n\nЛіцензія CC BY 4.0: https://creativecommons.org/licenses/by/4.0/ — у картах і звітах зазначати джерело.\n\nЗнято у 2021 році: окопів, вирв і руйнувань після 2022 року тут немає.\n",
                attribution::WORLDCOVER
            ),
        )?;
        for layer in ["occurrence", "seasonality"] {
            let tiles = gsw_tiles(area, layer);
            println!(
                "Вода JRC Global Surface Water ({layer}): {} тайлів",
                tiles.len()
            );
            for (name, url) in tiles {
                if !download(&url, &dir.join("water").join(&name), force)? {
                    println!("  на сервері немає: {name}");
                }
            }
        }
        std::fs::write(
            dir.join("water/ATTRIBUTION.md"),
            format!(
                "# Вода й паводки\n\n{}\n\nУмови: «produced under the Copernicus Programme and provided free of charge, without restriction of use».\n",
                attribution::JRC_GSW
            ),
        )?;
    }
    println!(
        "\nДалі: oversize maps import --osm {} --out {}",
        dir.join("osm/ukraine-latest.osm.pbf").display(),
        dir.join("kyiv").display()
    );
    println!("{}", attribution::OSM);
    println!("{}", attribution::COPERNICUS_DEM);
    if satellite {
        println!("{}", attribution::WORLDCOVER);
        println!("{}", attribution::JRC_GSW);
    }
    Ok(())
}

/// Місцевість для маршруту: супутникові шари з теки, рови й насипи з OSM.
pub fn load_terrain(
    root: &Path,
    obstacles: Option<&Path>,
    points: &[LatLon],
    margin_deg: f64,
) -> Result<ot_maps::Terrain> {
    let b = BBox::around(points, margin_deg);
    let mut t = ot_maps::Terrain::load_dir(root, b.as_ref())?;
    if let Some(o) = obstacles {
        t.load_obstacles(o, b.as_ref())?;
    }
    for d in t.describe() {
        println!("Місцевість: {d}");
    }
    Ok(t)
}

/// Що в точках за супутниковими даними й чи можна туди з'їхати з дороги.
pub fn cmd_terrain_probe(root: &Path, obstacles: Option<&Path>, points: &[LatLon]) -> Result<()> {
    let t = load_terrain(root, obstacles, points, 0.05)?;
    let policy = ot_maps::OffroadPolicy::default();
    for (p, c) in points.iter().zip(t.cells(points)?) {
        let class = c
            .class
            .map(|k| k.label_uk().to_string())
            .unwrap_or_else(|| "немає даних".into());
        let water = match (c.water.occurrence_pct, c.water.months) {
            (Some(o), Some(m)) if o > 0 || m > 0 => {
                format!("; вода {o}% часу, {m} міс. на рік")
            }
            _ => String::new(),
        };
        let ndmi = c.ndmi.map(|n| format!("; NDMI {n:.2}")).unwrap_or_default();
        let pass = match policy.passability(&c) {
            ot_maps::Passability::Blocked(r) => format!("непроїзно: {r}"),
            ot_maps::Passability::Conditional { note, .. } => format!("умовно: {note}"),
        };
        println!("  {:.5},{:.5}: {class}{water}{ndmi} → {pass}", p.lat, p.lon);
    }
    for l in ot_maps::terrain::LIMITS_UK {
        println!("  ! {l}");
    }
    for a in t.attribution() {
        println!("  Дані: {a}");
    }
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
    println!(
        "  ровів, насипів, струмків, окопів, огорож і боліт (terrain.geojson): {}",
        s.terrain_features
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
