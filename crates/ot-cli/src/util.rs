//! Спільні допоміжні функції та підкоманди.

use ot_ai::critic::check_clearance;
use ot_ai::ollama::{OllamaClient, OllamaText, OllamaVision};
use ot_ai::openai::OpenAiCompatible;
use ot_ai::pisar::{DanteBridge, ModelPisar, OutboxPisar, PisarChain, Question, SecondOpinion};
use ot_ai::pisar_parallel::Mode;
use ot_ai::translate::{translate_document, LlmTranslator, Translator};
use ot_ai::zir::Zir;
use ot_core::{Error, Lang, LatLon, Result, Shipment, Units};
use ot_documents::{build_all, DocContext, Document};
use ot_hazards::{HazardIndex, Policy};
use ot_localization::sim::SimResult;
use ot_maps::{DemSet, ElevationModel, RoadNetwork, Terrain};
use ot_perception::camera::{synthetic_frame, RgbImage};
use ot_perception::synthetic::{demo_scene, SceneLayout};
use ot_perception::{analyze_terrain, Envelope, PointCloud};
use ot_routing::{Planner, RoutePlan, RoutingOptions};
use ot_rules::{assess, Assessment, Facts, Jurisdiction};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Ui {
    pub lang: Lang,
    pub units: Units,
}

impl Ui {
    pub fn new(lang: &str, units: &str) -> Self {
        Self {
            lang: Lang::parse(lang).unwrap_or_default(),
            units: if units.eq_ignore_ascii_case("imperial") {
                Units::Imperial
            } else {
                Units::Metric
            },
        }
    }
}

/// Сьогоднішня дата РРРР-ММ-ДД (UTC) без зовнішніх бібліотек.
pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn load_rules(spec: &str) -> Result<Vec<Jurisdiction>> {
    spec.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let p = Path::new(s);
            if p.exists() {
                Jurisdiction::load(p)
            } else {
                Jurisdiction::builtin(s)
            }
        })
        .collect()
}

pub struct World {
    pub roads: RoadNetwork,
    pub hazards: HazardIndex,
    pub dem: Option<DemSet>,
    /// Місцевість за супутниковими даними й OSM (покрив, вода, рови), якщо підключено.
    pub terrain: Option<Terrain>,
}

/// Додаткові шари для маршруту: супутникові карти, рови з OSM, власні позначки над дорогою.
#[derive(clap::Args, Debug, Default, Clone)]
pub struct MapExtras {
    /// Тека з супутниковими шарами landcover/, water/, moisture/ (після `oversize maps fetch`)
    #[arg(long)]
    pub terrain: Option<PathBuf>,
    /// Рови, насипи, окопи, болота з OpenStreetMap (terrain.geojson після `oversize maps import`)
    #[arg(long)]
    pub obstacles: Option<PathBuf>,
    /// Власні позначки над дорогою (GeoJSON): антидронові сітки, крони дерев; `kind`, необов'язково `height_m`
    #[arg(long)]
    pub overhead_marks: Option<PathBuf>,
    /// Узяти сітки й гілки над дорогою з позначок водіїв (`oversize community`, тека OT_COMMUNITY_DIR)
    #[arg(long)]
    pub community: bool,
}

impl World {
    /// Підключити супутникові шари, рови з OSM і позначки над дорогою.
    pub fn attach(&mut self, ex: &MapExtras, area: &[LatLon]) -> Result<()> {
        if let Some(p) = &ex.overhead_marks {
            let (f, _) = ot_maps::geojson::load(p)?;
            let n = self.roads.apply_overhead_marks(&f, 15.0);
            println!(
                "Позначки над дорогою ({}): {} шт., позначено ділянок дороги: {n}",
                p.display(),
                f.len()
            );
        }
        if ex.community {
            let dir = crate::community::default_dir();
            let marks = crate::community::overhead_marks(&dir)?;
            let mut n = 0;
            for (f, tol) in &marks {
                n += self
                    .roads
                    .apply_overhead_marks(std::slice::from_ref(f), *tol);
            }
            println!(
                "Сітки й гілки з позначок водіїв ({}): {} шт., позначено ділянок дороги: {n}",
                dir.display(),
                marks.len()
            );
        }
        if let Some(root) = &ex.terrain {
            self.terrain = Some(crate::maps::load_terrain(
                root,
                ex.obstacles.as_deref(),
                area,
                0.3,
            )?);
        } else if ex.obstacles.is_some() {
            return Err(Error::invalid(
                "--obstacles працює разом з --terrain (тека супутникових шарів)",
            ));
        }
        Ok(())
    }
}

pub fn load_world(
    roads: &Path,
    hazards: Option<&Path>,
    dem: Option<&Path>,
    origin: LatLon,
    area: &[LatLon],
) -> Result<World> {
    let roads = RoadNetwork::load_geojson(roads)?;
    if roads.edges.is_empty() {
        return Err(Error::invalid("у файлі доріг немає жодної лінії"));
    }
    let hazards = match hazards {
        Some(p) => HazardIndex::load(p, Policy::default(), origin)?,
        None => HazardIndex::empty(origin),
    };
    // рельєф лише навколо початку й кінця (тайли області займають сотні МБ)
    let dem = dem
        .map(|p| crate::maps::load_dem_for(p, area, 0.5))
        .transpose()?;
    Ok(World {
        roads,
        hazards,
        dem,
        terrain: None,
    })
}

pub fn plan_route(
    w: &World,
    s: &Shipment,
    j: &Jurisdiction,
    from: LatLon,
    to: LatLon,
) -> Result<RoutePlan> {
    let mut p = Planner::new(
        &w.roads,
        &w.hazards,
        w.dem.as_ref().map(|d| d as &dyn ElevationModel),
    );
    if let Some(t) = &w.terrain {
        p = p.with_terrain(t);
    }
    p.plan(from, to, &s.convoy, &RoutingOptions::from_limits(&j.limits))
}

pub fn assess_with_route(j: &Jurisdiction, s: &Shipment, route: Option<&RoutePlan>) -> Assessment {
    let mut facts = Facts::default();
    if let Some(r) = route {
        facts = facts.with_route(&r.route_facts());
    }
    facts.set_flag("dangerous_goods", s.cargo.dangerous_goods.is_some());
    facts.set_flag("self_propelled", s.cargo.self_propelled);
    assess(j, &s.convoy, facts)
}

pub fn route_geojson(r: &RoutePlan) -> serde_json::Value {
    let coords: Vec<[f64; 2]> = r.polyline.iter().map(|p| [p.lon, p.lat]).collect();
    let mut features = vec![serde_json::json!({
        "type": "Feature",
        "properties": {"name": "маршрут", "length_km": r.length_m / 1000.0, "status": "чернетка", "attribution": r.attribution},
        "geometry": {"type": "LineString", "coordinates": coords}
    })];
    for s in &r.structures {
        features.push(serde_json::json!({
            "type": "Feature",
            "properties": {"kind": s.kind, "road": s.road, "detail": s.detail},
            "geometry": {"type": "Point", "coordinates": [s.location.lon, s.location.lat]}
        }));
    }
    for a in &r.access {
        let c: Vec<[f64; 2]> = a.polyline.iter().map(|p| [p.lon, p.lat]).collect();
        features.push(serde_json::json!({
            "type": "Feature",
            "properties": {"name": format!("під'їзд поза дорогою: {}", a.label), "length_m": a.length_m.round(),
                           "terrain_m": a.by_terrain, "conditions": a.conditions, "status": "умовно, лише після огляду"},
            "geometry": {"type": "LineString", "coordinates": c}
        }));
    }
    serde_json::json!({"type": "FeatureCollection", "features": features})
}

pub fn write_docs(docs: &[Document], dir: &Path) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut out = Vec::new();
    for d in docs {
        let md = dir.join(format!("{}.md", d.id));
        std::fs::write(&md, d.to_markdown())?;
        let docx = dir.join(format!("{}.docx", d.id));
        std::fs::write(&docx, ot_documents::docx::to_docx(d)?)?;
        out.push(md);
        out.push(docx);
    }
    Ok(out)
}

/// Перекладач ШІ, якщо локальна Ollama запущена; інакше None (буде словник без ШІ).
pub fn ai_translator() -> Option<Box<dyn Translator>> {
    let client = OllamaClient::default();
    if !client.is_running() {
        return None;
    }
    let model = std::env::var("OT_TEXT_MODEL").unwrap_or_else(|_| "qwen2.5:3b".into());
    Some(Box::new(LlmTranslator {
        model: OllamaText { client, model },
    }))
}

/// Перекладає документи й записує поруч з оригіналами: `<id>.<lang>.md` з позначкою «машинний переклад».
pub fn translate_docs(docs: &[Document], to: Lang, dir: &Path) -> Result<Vec<String>> {
    let tr = ai_translator();
    let mut log = Vec::new();
    for d in docs.iter().filter(|d| d.lang != to) {
        let t = translate_document(tr.as_deref(), &d.to_markdown(), d.lang, to);
        let code = format!("{to:?}").to_lowercase();
        let path = dir.join(format!("{}.{code}.md", d.id));
        let mut text = format!(
            "> **{}**\n>\n> Оригінал: {}.md ({})\n\n",
            t.banner, d.id, t.translator
        );
        if !t.missing_numbers.is_empty() {
            text.push_str(&format!(
                "> ⚠ У перекладі не знайдено чисел з оригіналу: {}. Перевірте вручну.\n\n",
                t.missing_numbers.join(", ")
            ));
        }
        text.push_str(&t.text);
        std::fs::write(&path, text)?;
        log.push(format!("{} → {} ({})", d.id, path.display(), t.translator));
    }
    Ok(log)
}

pub fn print_assessment(ui: &Ui, j: &Jurisdiction, a: &Assessment) {
    println!("== {} ({}) — {} ==", j.name, j.code, j.status);
    if a.exceedances.is_empty() {
        println!("Перевищень немає — звичайне перевезення.");
    }
    for e in &a.exceedances {
        let fmt = |v: f64| {
            if e.is_mass {
                ui.units.mass(v)
            } else {
                ui.units.length(v)
            }
        };
        println!(
            "  ⚠ {}: {} (допустимо {})",
            e.parameter,
            fmt(e.value),
            fmt(e.limit)
        );
    }
    for d in &a.data_issues {
        println!("  ! дані: {d}");
    }
    println!("{}:", ui.lang.t("permits"));
    for r in &a.requirements {
        println!(
            "  • {}{} — {}",
            r.rule.title,
            if r.rule.mandatory {
                ""
            } else {
                " (рекомендовано)"
            },
            r.rule.authority
        );
    }
}

pub fn print_route(ui: &Ui, r: &RoutePlan) {
    println!(
        "{}: {} ≈ {:.1} год",
        ui.lang.t("route"),
        ui.units.distance(r.length_m),
        r.est_hours
    );
    for (i, l) in r.legs.iter().enumerate() {
        println!(
            "  {}. {} — {}",
            i + 1,
            l.road,
            ui.units.distance(l.length_m)
        );
    }
    for s in &r.structures {
        println!("  ▲ {} ({}): {}", s.kind, s.road, s.detail);
    }
    for (k, v) in &r.excluded {
        println!("  ✖ уникнуто: {k} — {v}");
    }
    if let Some(d) = r.nearest_explosive_m {
        println!(
            "  Найближча відома зона мінної небезпеки: {}",
            ui.units.distance(d)
        );
    }
    for w in &r.warnings {
        println!("  ! {w}");
    }
    for a in &r.access {
        print_access(ui, a);
    }
    if let Some(t) = &r.terrain {
        for l in &t.limits {
            println!("  ? {l}");
        }
    }
    for a in &r.attribution {
        println!("  Карта: {a}");
    }
}

pub fn print_access(ui: &Ui, a: &ot_routing::AccessPlan) {
    println!(
        "  Під'їзд поза дорогою ({}): {} — УМОВНО, лише після огляду на місці",
        a.label,
        ui.units.distance(a.length_m)
    );
    for (k, v) in &a.by_terrain {
        println!("    · {k}: {}", ui.units.distance(*v));
    }
    for c in &a.conditions {
        println!("    умова: {c}");
    }
}

pub fn print_sim(r: &SimResult) {
    println!("Навігація без довіри до GPS ({} с руху):", r.duration_s);
    println!(
        "  похибка в кінці: злиття датчиків {:.1} м, лише одометрія {:.1} м, найбільша {:.1} м",
        r.final_error_fused_m, r.final_error_odometry_only_m, r.max_error_fused_m
    );
    println!(
        "  GNSS: прийнято {}, відкинуто/підміна {}, глушіння {}, прийнято підмінених: {}",
        r.gnss_trusted, r.gnss_rejected_or_spoofed, r.gnss_jammed, r.spoofed_fixes_accepted
    );
    for e in &r.events {
        println!("  · {e}");
    }
}

pub fn cmd_assess(ui: &Ui, shipment: &Path, rules: Option<&str>) -> Result<()> {
    let s = Shipment::load(shipment)?;
    for j in load_rules(rules.unwrap_or(&s.jurisdiction))? {
        let a = assess_with_route(&j, &s, None);
        print_assessment(ui, &j, &a);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_route(
    ui: &Ui,
    shipment: &Path,
    roads: &Path,
    hazards: Option<&Path>,
    dem: Option<&Path>,
    from: LatLon,
    to: LatLon,
    out: Option<&Path>,
    extras: &MapExtras,
) -> Result<()> {
    let s = Shipment::load(shipment)?;
    let j = load_rules(&s.jurisdiction)?.remove(0);
    let mut w = load_world(roads, hazards, dem, from, &[from, to])?;
    w.attach(extras, &[from, to])?;
    for wmsg in w.hazards.data_warnings(&today()) {
        println!("! {wmsg}");
    }
    let r = plan_route(&w, &s, &j, from, to)?;
    print_route(ui, &r);
    if let Some(a) = w.dem.as_ref().and_then(crate::maps::dem_attribution) {
        println!("  {a}");
    }
    if let Some(dir) = out {
        std::fs::create_dir_all(dir)?;
        std::fs::write(
            dir.join("marshrut.geojson"),
            serde_json::to_string_pretty(&route_geojson(&r))?,
        )?;
        std::fs::write(
            dir.join("skhema_marshrutu.svg"),
            ot_documents::svg::route_svg(&r, Some(&w.hazards)),
        )?;
        let src = crate::view::Sources {
            route_geojson: Some(route_geojson(&r)),
            roads: Some(roads),
            hazards,
            terrain: extras.obstacles.as_deref(),
            ..Default::default()
        };
        crate::view::write(
            &dir.join("karta.html"),
            &crate::view::layers(&src, ot_community::now_unix())?,
            &ot_documents::viewer::ViewerOptions::default(),
        )?;
        println!(
            "Збережено в {} (karta.html — офлайн-карта для браузера)",
            dir.display()
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_docs(
    ui: &Ui,
    shipment: &Path,
    roads: &Path,
    hazards: Option<&Path>,
    dem: Option<&Path>,
    from: LatLon,
    to: LatLon,
    out: &Path,
    rules: Option<&str>,
    translate_to: Option<&str>,
    extras: &MapExtras,
) -> Result<()> {
    let s = Shipment::load(shipment)?;
    let js = load_rules(rules.unwrap_or(&s.jurisdiction))?;
    let mut w = load_world(roads, hazards, dem, from, &[from, to])?;
    w.attach(extras, &[from, to])?;
    let route = plan_route(&w, &s, &js[0], from, to)?;
    print_route(ui, &route);
    let today = today();
    let assessments: Vec<Assessment> = js
        .iter()
        .map(|j| assess_with_route(j, &s, Some(&route)))
        .collect();
    std::fs::create_dir_all(out)?;
    let parts: Vec<(&Jurisdiction, &Assessment)> = js.iter().zip(assessments.iter()).collect();
    let plan = ot_publicist::plan(&parts);
    std::fs::write(
        out.join("plan_dozvoliv.md"),
        plan.to_markdown(&format!("План дозволів і погоджень: {}", s.id)),
    )?;
    std::fs::write(
        out.join("skhema_marshrutu.svg"),
        ot_documents::svg::route_svg(&route, Some(&w.hazards)),
    )?;
    std::fs::write(
        out.join("marshrut.geojson"),
        serde_json::to_string_pretty(&route_geojson(&route))?,
    )?;
    for (j, a) in &parts {
        let dir = out.join(j.code.to_lowercase());
        let docs = build_all(&DocContext {
            shipment: &s,
            jurisdiction: j,
            assessment: a,
            route: Some(&route),
            today: &today,
        });
        let files = write_docs(&docs, &dir)?;
        println!("{}: {} файлів у {}", j.code, files.len(), dir.display());
        if let Some(code) = translate_to.and_then(Lang::parse) {
            for l in translate_docs(&docs, code, &dir)? {
                println!("  переклад: {l}");
            }
        }
    }
    println!("План дозволів: {}", out.join("plan_dozvoliv.md").display());
    Ok(())
}

fn parse_path(s: &str) -> Result<Vec<(f64, f64)>> {
    let v: Vec<f64> = s
        .split(',')
        .map(|x| {
            x.trim()
                .parse::<f64>()
                .map_err(|_| Error::invalid("шлях: очікую числа через кому"))
        })
        .collect::<Result<_>>()?;
    if v.len() < 4 || !v.len().is_multiple_of(2) {
        return Err(Error::invalid("шлях: потрібно щонайменше дві точки x,y"));
    }
    Ok(v.chunks(2).map(|c| (c[0], c[1])).collect())
}

pub fn cmd_terrain(
    cloud: &Path,
    image: Option<&Path>,
    path: Option<&str>,
    shipment: Option<&Path>,
) -> Result<()> {
    let c = PointCloud::load_xyz(cloud)?;
    let cam = match image {
        Some(p) => Some(ot_perception::camera::FrameAnalyzer::analyze(
            &ot_perception::camera::ClassicFrameAnalyzer,
            &RgbImage::load_ppm(p)?,
        )?),
        None => None,
    };
    let path = path.map(parse_path).transpose()?;
    let env = match shipment {
        Some(p) => Envelope::from_convoy(&Shipment::load(p)?.convoy, 0.1, 0.25),
        None => Envelope {
            width_m: 3.0,
            height_m: 4.0,
            height_margin_m: 0.1,
            side_margin_m: 0.25,
            max_grade_pct: 8.0,
            max_cross_slope_pct: 5.0,
        },
    };
    let rep = analyze_terrain(&c, path.as_deref().map(|p| (p, &env)), cam)
        .ok_or_else(|| Error::invalid("порожня хмара точок"))?;
    println!("Точок: {}", rep.points);
    for f in &rep.findings {
        println!("  [{:?}] {}", f.severity, f.text);
    }
    Ok(())
}

pub fn cmd_zir(
    image: &Path,
    map_height: Option<f64>,
    lidar: Option<f64>,
    convoy: f64,
    margin: f64,
) -> Result<()> {
    let img = RgbImage::load_ppm(image)?;
    let r = Zir {
        model: Some(OllamaVision::default()),
    }
    .observe(&img)?;
    println!(
        "Зір ({}): {}",
        r.observation.source,
        serde_json::to_string(&r.observation)?
    );
    if let Some(f) = r.fallback_reason {
        println!("  запасний метод: {f}");
    }
    let d = check_clearance(
        map_height,
        lidar,
        r.observation.height_sign_m,
        convoy,
        margin,
    );
    println!(
        "Висота під спорудою: {:?} — {} (карта: {}; {})",
        d.verdict, d.action, d.map_says, d.sensors_say
    );
    Ok(())
}

/// Ліміт одночасних запитів зі змінної середовища (`0` чи сміття — значення за замовчуванням).
fn env_limit(var: &str, default: usize) -> usize {
    std::env::var(var)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(default)
}

pub fn pisar_chain(allow_remote: bool, outbox: &Path) -> PisarChain {
    let mut sources: Vec<Box<dyn SecondOpinion>> = Vec::new();
    let client = OllamaClient {
        timeout: Duration::from_secs(120),
        ..Default::default()
    };
    if client.is_running() {
        let model = std::env::var("OT_TEXT_MODEL").unwrap_or_else(|_| "qwen2.5:3b".into());
        sources.push(Box::new(ModelPisar {
            model: OllamaText { client, model },
            remote: false,
            // Одна відеокарта фактично відповідає по черзі.
            max_parallel: env_limit("OT_OLLAMA_PARALLEL", 1),
        }));
    }
    if let (Ok(url), Ok(model)) = (
        std::env::var("OT_OPENAI_URL"),
        std::env::var("OT_OPENAI_MODEL"),
    ) {
        sources.push(Box::new(ModelPisar {
            model: OpenAiCompatible {
                base_url: url,
                model,
                api_key_env: std::env::var("OT_OPENAI_KEY_ENV").ok(),
                timeout: Duration::from_secs(120),
            },
            remote: true,
            max_parallel: env_limit("OT_OPENAI_PARALLEL", 4),
        }));
    }
    if let Ok(url) = std::env::var("OT_DANTE_URL") {
        sources.push(Box::new(DanteBridge {
            url,
            // Кожен запит — вкладка Chrome: кілька, а не десятки.
            max_parallel: env_limit("OT_DANTE_PARALLEL", 3),
        }));
    }
    sources.push(Box::new(OutboxPisar {
        dir: outbox.to_path_buf(),
    }));
    PisarChain {
        sources,
        allow_remote,
        redact_remote: true,
    }
}

pub struct PisarArgs {
    pub questions: Vec<String>,
    pub context: String,
    pub questions_file: Option<PathBuf>,
    pub docs: Option<PathBuf>,
    pub docs_ask: String,
    pub route: Option<PathBuf>,
    pub route_ask: String,
    pub compare: bool,
    pub parallel: usize,
    pub report: Option<PathBuf>,
    pub allow_remote: bool,
    pub outbox: PathBuf,
}

fn with_extra(main: String, extra: &str) -> String {
    if extra.is_empty() {
        main
    } else {
        format!("{main}\n\n{extra}")
    }
}

/// Кожен документ (.md, .txt) з теки — окреме питання з текстом документа як контекстом.
pub fn questions_from_docs(dir: &Path, ask: &str, extra: &str) -> Result<Vec<Question>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension().and_then(|x| x.to_str()),
                    Some("md") | Some("txt")
                )
        })
        .collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        if text.trim().is_empty() {
            continue;
        }
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        out.push(Question {
            topic: format!("документ {name}"),
            context: with_extra(text, extra),
            ask: ask.into(),
        });
    }
    Ok(out)
}

/// Кожна споруда чи перешкода на маршруті (точки з GeoJSON маршруту) — окреме питання.
pub fn questions_from_route(path: &Path, ask: &str, extra: &str) -> Result<Vec<Question>> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let features = v["features"]
        .as_array()
        .ok_or_else(|| Error::invalid("у GeoJSON маршруту немає features"))?;
    let mut out = Vec::new();
    for f in features {
        if f["geometry"]["type"] != "Point" {
            continue;
        }
        let c = &f["geometry"]["coordinates"];
        let (Some(lon), Some(lat)) = (c[0].as_f64(), c[1].as_f64()) else {
            continue;
        };
        let p = &f["properties"];
        let text = |k: &str| p[k].as_str().unwrap_or("").to_string();
        let (kind, road, detail) = (text("kind"), text("road"), text("detail"));
        out.push(Question {
            topic: format!("ділянка: {road} ({kind})"),
            context: with_extra(
                format!("{kind}: {detail}. Дорога: {road}. Координати: {lat:.5}, {lon:.5}."),
                extra,
            ),
            ask: ask.into(),
        });
    }
    Ok(out)
}

pub fn collect_questions(a: &PisarArgs) -> Result<Vec<Question>> {
    let mut qs: Vec<Question> = a
        .questions
        .iter()
        .map(|ask| Question {
            topic: "великогабаритне перевезення".into(),
            context: a.context.clone(),
            ask: ask.clone(),
        })
        .collect();
    if let Some(f) = &a.questions_file {
        let mut more: Vec<Question> = serde_json::from_str(&std::fs::read_to_string(f)?)?;
        for q in &mut more {
            if q.topic.is_empty() {
                q.topic = "великогабаритне перевезення".into();
            }
        }
        qs.extend(more);
    }
    if let Some(d) = &a.docs {
        qs.extend(questions_from_docs(d, &a.docs_ask, &a.context)?);
    }
    if let Some(r) = &a.route {
        qs.extend(questions_from_route(r, &a.route_ask, &a.context)?);
    }
    Ok(qs)
}

pub fn cmd_pisar(a: &PisarArgs) -> Result<()> {
    let qs = collect_questions(a)?;
    if qs.is_empty() {
        return Err(Error::invalid(
            "немає питань: дайте --question, --questions-file, --docs або --route",
        ));
    }
    let chain = pisar_chain(a.allow_remote, &a.outbox);
    let mode = if a.compare { Mode::All } else { Mode::First };
    // Одне питання в звичному режимі — як раніше: ланцюжок до першої відповіді.
    if qs.len() == 1 && mode == Mode::First && a.report.is_none() {
        let (ans, log) = chain.ask(&qs[0])?;
        for l in log {
            println!("  · {l}");
        }
        println!("Писар ({}): {}", ans.source, ans.text);
        return Ok(());
    }
    println!(
        "Писар: питань {}, одночасно до {} ({})",
        qs.len(),
        a.parallel.max(1),
        if a.compare {
            "усі джерела водночас"
        } else {
            "перше джерело, що відповіло"
        }
    );
    let report = chain.ask_many(&qs, mode, a.parallel);
    let md = report.to_markdown();
    match &a.report {
        Some(path) => {
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(path, &md)?;
            println!("Звіт: {}", path.display());
            let dis = report.disagreements();
            if !dis.is_empty() {
                let nums: Vec<String> = dis.iter().map(|i| (i + 1).to_string()).collect();
                println!("Джерела розходяться в питаннях: {}", nums.join(", "));
            }
        }
        None => print!("{md}"),
    }
    Ok(())
}

pub fn cmd_rules(show: Option<&str>) -> Result<()> {
    match show {
        None => {
            println!(
                "Вбудовані правила: {}",
                Jurisdiction::builtin_codes().join(", ")
            );
            println!("Свої правила: скопіюйте crates/ot-rules/jurisdictions/generic.json і передайте шлях у --rules.");
        }
        Some(code) => {
            let j = Jurisdiction::builtin(code)?;
            let l = &j.limits;
            println!("{} ({}) — {}", j.name, j.code, j.status);
            println!(
                "  ширина {} м, висота {} м, довжина {} м, маса {} т, вісь {} т",
                l.width_m, l.height_m, l.length_m, l.gross_mass_t, l.single_axle_t
            );
            for r in &j.requirements {
                println!("  • {} — коли: {}", r.title, r.when.describe());
            }
            for s in &j.sources {
                println!("  джерело: {} — {}", s.title, s.url);
            }
        }
    }
    Ok(())
}

pub fn cmd_sample(out: &Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    demo_scene(&SceneLayout::default(), 42).save_xyz(&out.join("scene.xyz"))?;
    std::fs::write(out.join("frame.ppm"), synthetic_frame(320, 240).to_ppm())?;
    println!(
        "Записано {} і {}",
        out.join("scene.xyz").display(),
        out.join("frame.ppm").display()
    );
    Ok(())
}

pub fn print_route_sim(r: &ot_localization::route_sim::RouteSimResult) {
    println!(
        "Навігація вздовж маршруту з карти: {:.1} км за {:.0} с",
        r.length_m / 1000.0,
        r.duration_s
    );
    println!(
        "  орієнтирів з карти біля маршруту: {}; звірок лідара: {}; звірок з рельєфом: {} (відкинуто як неоднозначні: {})",
        r.landmarks_near_route, r.lidar_fixes, r.terrain_fixes, r.terrain_rejected
    );
    println!(
        "  похибка: в кінці {:.1} м (злиття) проти {:.1} м (лише одометрія); середня {:.1} м, найбільша {:.1} м",
        r.final_error_fused_m, r.final_error_odometry_only_m, r.mean_error_fused_m, r.max_error_fused_m
    );
    println!(
        "  GNSS: прийнято {}, відкинуто/підміна {}, глушіння {}, прийнято підмінених: {}",
        r.gnss_trusted, r.gnss_rejected_or_spoofed, r.gnss_jammed, r.spoofed_fixes_accepted
    );
    if r.radio_fixes + r.radio_rejected + r.radio_emitters_learned > 0 {
        println!(
            "  радіо: вивчено точок Wi-Fi {}, поправок прийнято {}, відкинуто {}",
            r.radio_emitters_learned, r.radio_fixes, r.radio_rejected
        );
    }
    if r.constellation_outliers > 0 {
        println!(
            "  окрему систему відкинуто як розбіжну з іншими: {} разів",
            r.constellation_outliers
        );
    }
    for e in &r.events {
        println!("  · {e}");
    }
    println!(
        "  (датчики симульовані; {})",
        if r.landmarks_near_route > 0 {
            "орієнтири й рельєф з карти справжні"
        } else {
            "рельєф справжній, орієнтирів немає"
        }
    );
}

/// Перша лінія з GeoJSON маршруту (з команд route чи demo).
pub fn route_line(path: &Path) -> Result<Vec<LatLon>> {
    let (f, _) = ot_maps::geojson::load(path)?;
    f.into_iter()
        .find_map(|f| match f.geometry {
            ot_maps::Geometry::LineString(l) => Some(l),
            _ => None,
        })
        .ok_or_else(|| Error::invalid(format!("{}: немає лінії маршруту", path.display())))
}

/// Навігація без GPS уздовж справжнього маршруту: орієнтири з OSM, рельєф з DEM.
pub fn cmd_localize_route(
    route: &Path,
    landmarks: Option<&Path>,
    dem: Option<&Path>,
    opts: &ot_localization::route_sim::RouteSimOptions,
    round_trip: bool,
) -> Result<ot_localization::route_sim::RouteSimResult> {
    use ot_localization::route_sim::simulate_route;
    let mut line = route_line(route)?;
    if round_trip {
        // обрізати до половини довжини поїздки й повернутися тією самою дорогою
        let half = opts.max_length_m / 2.0;
        let mut acc = 0.0;
        for i in 1..line.len() {
            let d = line[i - 1].haversine_m(&line[i]);
            if acc + d >= half {
                // точка розвороту точно на половині поїздки
                let t = (half - acc) / d.max(1e-9);
                let (a, b) = (line[i - 1], line[i]);
                line.truncate(i);
                line.push(LatLon::new(
                    a.lat + t * (b.lat - a.lat),
                    a.lon + t * (b.lon - a.lon),
                ));
                break;
            }
            acc += d;
        }
        let back: Vec<LatLon> = line.iter().rev().skip(1).copied().collect();
        line.extend(back);
    }
    let frame = ot_core::LocalFrame::new(line[0]);
    let path: Vec<(f64, f64)> = line.iter().map(|p| frame.to_xy(p)).collect();
    let near = ot_maps::BBox::around(&line, 0.01).expect("непорожній маршрут");
    let lm: Vec<(f64, f64)> = match landmarks {
        Some(p) => ot_maps::geojson::load(p)?
            .0
            .into_iter()
            .filter_map(|f| match f.geometry {
                ot_maps::Geometry::Point(q) if near.contains(&q) => Some(frame.to_xy(&q)),
                _ => None,
            })
            .collect(),
        None => Vec::new(),
    };
    let d = dem
        .map(|p| crate::maps::load_dem_for(p, &line, 0.05))
        .transpose()?;
    let hm = d
        .as_ref()
        .map(|d| move |x: f64, y: f64| d.elevation(&frame.to_latlon(x, y)));
    let r = simulate_route(
        &path,
        &lm,
        hm.as_ref().map(|f| f as &dyn ot_localization::HeightMap),
        opts,
    )
    .ok_or_else(|| Error::invalid("маршрут закороткий для симуляції"))?;
    print_route_sim(&r);
    if let Some(a) = d.as_ref().and_then(crate::maps::dem_attribution) {
        println!("  {a}");
    }
    if landmarks.is_some() {
        println!("  Орієнтири: {}", ot_maps::attribution::OSM_SHORT);
    }
    Ok(r)
}

/// Журнал NMEA: епохи, де системи розходяться між собою, і ознаки глушіння.
pub fn cmd_gnss_check(path: &Path, agree_m: f64) -> Result<()> {
    use ot_localization::nmea::epochs;
    use ot_localization::{Ekf, GnssGuard, GnssTrust, Pose2};
    use std::collections::BTreeMap;
    let text = std::fs::read_to_string(path)?;
    let ep = epochs(&text);
    let first = ep
        .iter()
        .flat_map(|e| e.1.iter())
        .next()
        .ok_or_else(|| Error::invalid("у файлі немає рядків GGA з рішенням"))?;
    let frame = ot_core::LocalFrame::new(LatLon::new(first.lat, first.lon));
    // приймач стоїть або рухається невідомо як: фільтр з великою невизначеністю, лише для звірки систем
    let mut guard = GnssGuard::default();
    let mut systems: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let (mut agreed, mut split, mut jammed) = (0, 0, 0);
    for (t, fixes) in &ep {
        let cf: Vec<_> = fixes.iter().map(|f| f.to_fix(&frame, *t)).collect();
        let ekf = Ekf::new(Pose2::new(cf[0].fix.x, cf[0].fix.y, 0.0), 1e4, 3.0);
        let r = guard.check_multi(&ekf, &cf, true, agree_m);
        for f in &cf {
            let e = systems.entry(f.system.label().to_string()).or_default();
            e.0 += 1;
            if r.outliers.contains(&f.system) {
                e.1 += 1;
            }
        }
        match r.trust {
            GnssTrust::DegradedJamming => jammed += 1,
            GnssTrust::Trusted if r.outliers.is_empty() => agreed += 1,
            _ => split += 1,
        }
    }
    println!(
        "Епох: {}; узгоджені {agreed}, з розбіжностями {split}, глушіння {jammed}",
        ep.len()
    );
    for (name, (n, out)) in &systems {
        println!("  {name}: рішень {n}, розходиться з іншими {out}");
    }
    if split > 0 {
        println!("  ! Розбіжність систем — ознака підміни однієї з них: у русі ця система не використовується");
    }
    Ok(())
}
