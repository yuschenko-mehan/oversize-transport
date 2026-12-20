//! Команди мультимодального плану: `oversize multimodal` і `oversize maps import-modes`.

use crate::util::load_rules;
use ot_core::{Error, LatLon, Result, Shipment};
use ot_hazards::{HazardIndex, Policy};
use ot_maps::osm_modes::{import_modes_file, ModesImportOptions};
use ot_maps::overhead::obstacles_from_features;
use ot_maps::terminals::load_terminals;
use ot_maps::{BBox, RailNetwork, RoadNetwork, WaterNetwork};
use ot_multimodal::report::hours;
use ot_multimodal::{
    compare, Comparison, ModeRules, MultimodalInput, MultimodalOptions, OverheadAllowances,
    Vehicles,
};
use std::path::{Path, PathBuf};

pub struct MmArgs {
    pub shipment: PathBuf,
    pub roads: PathBuf,
    pub rail: Option<PathBuf>,
    pub water: Option<PathBuf>,
    pub terminals: PathBuf,
    pub vehicles: PathBuf,
    pub hazards: Option<PathBuf>,
    pub dem: Option<PathBuf>,
    /// Позначки над дорогою (сітки, крони) — як у `route --overhead-marks`.
    pub overhead_marks: Option<PathBuf>,
    /// Заміряні перешкоди над коліями й водними шляхами (ЛЕП, кабелі, мости).
    pub mode_obstacles: Option<PathBuf>,
    pub rules: Option<String>,
    pub modes_rules: Option<String>,
    pub from: String,
    pub to: String,
    pub allow_power_line_lift: bool,
    pub max_terminal_km: f64,
    pub out: Option<PathBuf>,
}

pub fn load_mode_rules(spec: &str) -> Result<ModeRules> {
    let p = Path::new(spec);
    if p.exists() {
        ModeRules::load(p)
    } else {
        ModeRules::builtin(spec)
    }
}

pub fn cmd_multimodal(a: &MmArgs) -> Result<Comparison> {
    let s = Shipment::load(&a.shipment)?;
    let from = LatLon::parse(&a.from)?;
    let to = LatLon::parse(&a.to)?;
    let road_rules = load_rules(a.rules.as_deref().unwrap_or(&s.jurisdiction))?
        .into_iter()
        .next()
        .ok_or_else(|| Error::invalid("не задано правил"))?;
    let modes = load_mode_rules(a.modes_rules.as_deref().unwrap_or(&s.jurisdiction))?;
    let mut roads = RoadNetwork::load_geojson(&a.roads)?;
    if let Some(p) = &a.overhead_marks {
        let (f, _) = ot_maps::geojson::load(p)?;
        let n = roads.apply_overhead_marks(&f, 15.0);
        println!("Позначки над дорогою: {} → {n} ділянок доріг", p.display());
    }
    let mut rail = a
        .rail
        .as_deref()
        .map(RailNetwork::load_geojson)
        .transpose()?;
    let mut water = a
        .water
        .as_deref()
        .map(WaterNetwork::load_geojson)
        .transpose()?;
    if let Some(p) = &a.mode_obstacles {
        let (f, _) = ot_maps::geojson::load(p)?;
        let obs = obstacles_from_features(&f);
        let nr = rail.as_mut().map_or(0, |g| g.add_obstacles(&obs, 30.0));
        let nw = water.as_mut().map_or(0, |g| g.add_obstacles(&obs, 80.0));
        println!(
            "Перешкоди над коліями й водою: {} → колій {nr}, водних ділянок {nw}",
            p.display()
        );
    }
    let terminals = load_terminals(&a.terminals)?;
    let vehicles = Vehicles::load(&a.vehicles)?;
    let hazards = match &a.hazards {
        Some(p) => HazardIndex::load(p, Policy::default(), from)?,
        None => HazardIndex::empty(from),
    };
    let dem = a
        .dem
        .as_deref()
        .map(|p| crate::maps::load_dem_for(p, &[from, to], 0.5))
        .transpose()?;
    let input = MultimodalInput {
        shipment: &s,
        roads: &roads,
        rail: rail.as_ref(),
        water: water.as_ref(),
        terminals: &terminals,
        vehicles: &vehicles,
        hazards: &hazards,
        dem: dem.as_ref().map(|d| d as &dyn ot_maps::ElevationModel),
        road_rules: &road_rules,
        mode_rules: &modes,
    };
    let o = MultimodalOptions {
        allow: OverheadAllowances {
            power_line_lift: a.allow_power_line_lift,
        },
        max_terminal_km: a.max_terminal_km,
        ..Default::default()
    };
    let c = compare(&input, from, to, &o)?;
    print_comparison(&c);
    if let Some(out) = &a.out {
        write_comparison(&c, out)?;
        println!("Звіт: {}", out.join("porivnyannya.md").display());
    }
    Ok(c)
}

pub fn write_comparison(c: &Comparison, out: &Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    std::fs::write(out.join("porivnyannya.md"), c.to_markdown())?;
    std::fs::write(
        out.join("varianty.geojson"),
        serde_json::to_string_pretty(&c.to_geojson())?,
    )?;
    Ok(())
}

pub fn print_comparison(c: &Comparison) {
    println!("Варіанти перевезення {}:", c.shipment);
    for (i, o) in c.options.iter().enumerate() {
        let km: Vec<String> = o
            .km_by_mode
            .iter()
            .map(|(k, v)| format!("{k} {v:.0} км"))
            .collect();
        println!(
            "  {}{}. {} — {}; {}; перевантажень {}, заміряти {}, підняти дроти {}, кроків дозволів {}",
            if c.recommended == Some(i) { "★ " } else { "  " },
            i + 1,
            o.label,
            hours(o.total_hours),
            km.join(", "),
            o.transfers.len(),
            o.unknowns,
            o.coordinations,
            o.permits.items.len()
        );
    }
    for (k, v) in &c.rejected {
        println!("  ✗ {k}: {v}");
    }
    for w in &c.warnings {
        println!("  ! {w}");
    }
    println!("  (час — оцінка за припущеннями з правил, не норма)");
}

pub fn cmd_import_modes(osm: &Path, area: &BBox, out: &Path, all_rivers: bool) -> Result<()> {
    let o = ModesImportOptions {
        all_rivers,
        ..ModesImportOptions::new(*area)
    };
    println!(
        "Імпорт залізниць, водних шляхів і точок перевантаження з {}…",
        osm.display()
    );
    let t = std::time::Instant::now();
    let m = import_modes_file(osm, &o)?;
    let name = osm
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    m.write_dir(out, &name)?;
    let s = &m.stats;
    println!(
        "Готово за {:.0} с: {}\n  колій {} ({:.0} км, електрифікованих {}), ЛЕП над коліями {}, мостів над коліями {}\n  \
         водних шляхів {} ({:.0} км), шлюзів {}, ЛЕП і кабелів над водою {}, мостів {}\n  кандидатів на перевантаження {} (кранів {}) — обладнання підтвердити у власників",
        t.elapsed().as_secs_f64(),
        out.display(),
        s.rail_ways,
        s.rail_km,
        s.electrified_ways,
        s.power_line_crossings_rail,
        s.bridges_over_rail,
        s.water_ways,
        s.water_km,
        s.locks,
        s.power_line_crossings_water,
        s.bridges_over_water,
        s.terminal_candidates,
        s.cranes
    );
    Ok(())
}
