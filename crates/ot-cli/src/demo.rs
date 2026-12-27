//! Наскрізне демо: перевезення бульдозера тралом з бази в Києві в обхід низького шляхопроводу
//! й демо-зони мінної небезпеки, з аналізом датчиків, навігацією без GPS і документами.

use crate::util::*;
use ot_ai::critic::{cross_check, MapExpectation, SensorEvidence, Verdict};
use ot_ai::ollama::OllamaVision;
use ot_ai::pisar::Question;
use ot_ai::zir::Zir;
use ot_core::{Lang, LatLon, Result, Shipment};
use ot_documents::{build_all, DocContext};
use ot_perception::camera::{synthetic_frame, RgbImage};
use ot_perception::synthetic::{demo_scene, SceneLayout};
use ot_perception::{analyze_terrain, Envelope, ObstacleKind, PointCloud};
use std::fmt::Write as _;
use std::path::Path;

pub fn run(
    ui: &Ui,
    data: &Path,
    out: &Path,
    shipment: Option<&Path>,
    real: Option<&Path>,
) -> Result<()> {
    let mut rep = String::new();
    let today = today();
    let sp = shipment
        .map(Path::to_path_buf)
        .unwrap_or_else(|| data.join("shipments/bulldozer_lowbed.json"));
    let s = Shipment::load(&sp)?;
    let ua = load_rules(&s.jurisdiction)?.remove(0);
    let from = LatLon::new(50.400, 30.500);
    let to = LatLon::new(49.800, 30.110);
    std::fs::create_dir_all(out)?;
    writeln!(rep, "# Демо-звіт: {} ({today})\n", s.id).ok();
    writeln!(
        rep,
        "> Усі дані демонстраційні й вигадані. Документи — чернетки.\n"
    )
    .ok();

    println!("━━ 1. Вантаж і правила ━━");
    let pre = assess_with_route(&ua, &s, None);
    print_assessment(ui, &ua, &pre);

    println!("\n━━ 2. Офлайн-карта й маршрут ━━");
    let w = load_world(
        &data.join("roads_demo.geojson"),
        Some(&data.join("hazards_demo.geojson")),
        Some(&data.join("dem_demo.asc")),
        from,
        &[from, to],
    )?;
    println!(
        "Доріг у графі: {} ребер, небезпечних зон: {} (вибухонебезпечних: {})",
        w.roads.edges.len(),
        w.hazards.zones.len(),
        w.hazards.explosive_zone_count()
    );
    for m in w.hazards.data_warnings(&today) {
        println!("! {m}");
    }
    let route = plan_route(&w, &s, &ua, from, to)?;
    print_route(ui, &route);
    let a = assess_with_route(&ua, &s, Some(&route));
    writeln!(
        rep,
        "## Маршрут\n\n{} км, {} ділянок. Уникнуто: {}.\n",
        (route.length_m / 100.0).round() / 10.0,
        route.legs.len(),
        route
            .excluded
            .iter()
            .map(|(k, v)| format!("{k} ({v})"))
            .collect::<Vec<_>>()
            .join("; ")
    )
    .ok();
    for l in &route.legs {
        writeln!(rep, "- {} — {:.1} км", l.road, l.length_m / 1000.0).ok();
    }

    if data.join("terrain_demo/landcover").is_dir() {
        println!("\n━━ 2б. Місцевість із супутника: узбіччя, крони, сітки, під'їзд полем ━━");
        terrain_section(ui, data, &s, &ua, from, out, &mut rep)?;
    }
    if data.join("multimodal/rail.geojson").exists() {
        println!(
            "\n━━ 2в. Залізниця, вода й перевантаження; ЛЕП, сітки й мости на всьому шляху ━━"
        );
        multimodal_section(data, out, &mut rep)?;
    }

    println!("\n━━ 3. Публіцист: дозволи й погодження ━━");
    let plan = ot_publicist::plan(&[(&ua, &a)]);
    for (n, &i) in plan.top3.iter().enumerate() {
        let it = &plan.items[i];
        println!("  Топ-{}: {} — {}", n + 1, it.what, it.next_step);
    }
    println!(
        "  Найраніше перевезення: через ~{} робочих днів після подання",
        plan.earliest_start_working_days
    );
    std::fs::write(
        out.join("plan_dozvoliv.md"),
        plan.to_markdown(&format!("План дозволів і погоджень: {}", s.id)),
    )?;
    writeln!(rep, "\n## Дозволи\n\nДив. plan_dozvoliv.md. Топ-3:\n").ok();
    for &i in &plan.top3 {
        writeln!(rep, "- {}", plan.items[i].what).ok();
    }

    println!("\n━━ 4. Документи (чернетки) ━━");
    let docs = build_all(&DocContext {
        shipment: &s,
        jurisdiction: &ua,
        assessment: &a,
        route: Some(&route),
        today: &today,
    });
    let docs_dir = out.join("docs");
    let files = write_docs(&docs, &docs_dir)?;
    std::fs::write(
        docs_dir.join("skhema_marshrutu.svg"),
        ot_documents::svg::route_svg(&route, Some(&w.hazards)),
    )?;
    std::fs::write(
        out.join("marshrut.geojson"),
        serde_json::to_string_pretty(&route_geojson(&route))?,
    )?;
    let (roads_p, hazards_p) = (
        data.join("roads_demo.geojson"),
        data.join("hazards_demo.geojson"),
    );
    let src = crate::view::Sources {
        route_geojson: Some(route_geojson(&route)),
        roads: Some(&roads_p),
        hazards: Some(&hazards_p),
        ..Default::default()
    };
    crate::view::write(
        &out.join("karta.html"),
        &crate::view::layers(&src, ot_community::now_unix())?,
        &ot_documents::viewer::ViewerOptions {
            title: format!("Демо: {} (вигадані дані)", s.id),
            notices: vec!["Демо-дані вигадані: дороги, зони й споруди не реальні.".into()],
            margin_km: None,
        },
    )?;
    println!("  {}", out.join("karta.html").display());
    for f in &files {
        println!("  {}", f.display());
    }

    println!("\n━━ 5. Закордон: ті самі дані за правилами Польщі + машинний переклад польською ━━");
    let pl = ot_rules::Jurisdiction::builtin("PL")?;
    let a_pl = assess_with_route(&pl, &s, Some(&route));
    let intl = out.join("international");
    let docs_pl = build_all(&DocContext {
        shipment: &s,
        jurisdiction: &pl,
        assessment: &a_pl,
        route: Some(&route),
        today: &today,
    });
    write_docs(&docs_pl, &intl.join("pl"))?;
    let plan2 = ot_publicist::plan(&[(&ua, &a), (&pl, &a_pl)]);
    std::fs::write(
        intl.join("plan_dozvoliv_UA_PL.md"),
        plan2.to_markdown("План дозволів: Україна → Польща"),
    )?;
    for l in translate_docs(&docs_pl, Lang::Pl, &intl.join("pl"))? {
        println!("  переклад: {l}");
    }
    println!("  кроків за обома країнами: {}", plan2.items.len());

    println!("\n━━ 6. Лідар і камера: рельєф, насипи, ліс, дріт над дорогою ━━");
    let sensors = out.join("sensors");
    std::fs::create_dir_all(&sensors)?;
    // дріт над дорогою насправді нижчий, ніж записано в карті
    let layout = SceneLayout {
        wire_height: 4.3,
        ..SceneLayout::default()
    };
    demo_scene(&layout, 42).save_xyz(&sensors.join("scene.xyz"))?;
    std::fs::write(
        sensors.join("frame.ppm"),
        synthetic_frame(320, 240).to_ppm(),
    )?;
    let cloud = PointCloud::load_xyz(&sensors.join("scene.xyz"))?;
    let frame = RgbImage::load_ppm(&sensors.join("frame.ppm"))?;
    let env = Envelope::from_convoy(&s.convoy, ua.limits.clearance_height_margin_m, 0.25);
    let path = [(2.0, 0.0), (78.0, 0.0)];
    let cam = ot_perception::camera::FrameAnalyzer::analyze(
        &ot_perception::camera::ClassicFrameAnalyzer,
        &frame,
    )?;
    let terrain = analyze_terrain(&cloud, Some((&path, &env)), Some(cam))
        .ok_or_else(|| ot_core::Error::invalid("порожня хмара"))?;
    println!("Точок лідара: {}", terrain.points);
    writeln!(rep, "\n## Лідар і камера (синтетична сцена)\n").ok();
    for f in &terrain.findings {
        println!("  [{:?}] {}", f.severity, f.text);
        writeln!(rep, "- [{:?}] {}", f.severity, f.text).ok();
    }

    println!("\n━━ 7. Зір і критик карти: висота під дротом ━━");
    let zir = Zir {
        model: Some(OllamaVision::default()),
    }
    .observe(&frame)?;
    println!(
        "Зір ({}): дорога={:?}, ліс={:?}",
        zir.observation.source, zir.observation.road_visible, zir.observation.forest
    );
    if let Some(r) = &zir.fallback_reason {
        println!("  модель зору недоступна ({r}) — використано класичний аналіз");
    }
    let corridor = terrain.corridor.as_ref();
    let evidence = SensorEvidence {
        lidar_overhead_m: corridor.and_then(|c| c.min_overhead_m),
        lidar_embankment: !terrain.relief.is_empty(),
        lidar_forest: terrain
            .obstacles
            .iter()
            .any(|o| o.kind == ObstacleKind::Forest),
        vision: Some(zir.observation.clone()),
    };
    // карта стверджує, що ЛЕП тут висить на 4.9 м — перевіряємо реальність
    let expectation = MapExpectation {
        road: true,
        forest: true,
        power_line: true,
        max_height_m: Some(4.9),
        ..Default::default()
    };
    let checks = cross_check(
        &expectation,
        &evidence,
        s.convoy.height_m,
        ua.limits.clearance_height_margin_m,
    );
    writeln!(rep, "\n## Звірка карти з датчиками\n").ok();
    for d in &checks {
        println!(
            "  [{:?}] {} — карта: {}; датчики: {}. {}",
            d.verdict, d.what, d.map_says, d.sensors_say, d.action
        );
        writeln!(rep, "- [{:?}] {} — {}", d.verdict, d.what, d.action).ok();
    }
    if checks.iter().any(|d| d.verdict == Verdict::Stop) {
        println!("  → рух зупинено до з'ясування: саме для цього потрібна перевірка лідаром перед спорудою");
    }

    println!("\n━━ 8. Навігація без GPS: підміна й глушіння ━━");
    let sim = ot_localization::sim::simulate_drive(5, true);
    print_sim(&sim);
    writeln!(rep, "\n## Навігація без GPS\n\nПохибка: {:.1} м (злиття) проти {:.1} м (лише одометрія). Підмінених фіксів прийнято: {}.", sim.final_error_fused_m, sim.final_error_odometry_only_m, sim.spoofed_fixes_accepted).ok();

    println!("\n━━ 9. Писар: друга думка ━━");
    let q = Question {
        topic: "проїзд під ЛЕП".into(),
        context: format!(
            "Автопоїзд висотою {:.2} м; карта каже 4.9 м, лідар виміряв {:?} м.",
            s.convoy.height_m, evidence.lidar_overhead_m
        ),
        ask: "Що робити далі: об'їзд чи погодження підняття дротів, і з ким саме погоджувати?"
            .into(),
    };
    match pisar_chain(false, &out.join("pisar")).ask(&q) {
        Ok((ans, log)) => {
            for l in log {
                println!("  · {l}");
            }
            println!("  {} : {}", ans.source, ans.text);
        }
        Err(e) => println!("  Писар: {e}"),
    }

    if let Some(dir) = real {
        println!("\n━━ 10. Справжні карти: OpenStreetMap і рельєф Copernicus ━━");
        real_section(ui, dir, &s, &ua, out, &mut rep)?;
    }

    writeln!(
        rep,
        "\n## Мінна безпека\n\n{}\n",
        ot_hazards::MINE_DISCLAIMER
    )
    .ok();
    std::fs::write(out.join("ZVIT.md"), &rep)?;
    println!("\nГотово. Звіт: {}", out.join("ZVIT.md").display());
    Ok(())
}

/// Маршрут до майданчика поза дорогою з демо-місцевістю (коди як в ESA WorldCover, вода як у JRC).
fn terrain_section(
    ui: &Ui,
    data: &Path,
    s: &Shipment,
    j: &ot_rules::Jurisdiction,
    from: LatLon,
    out: &Path,
    rep: &mut String,
) -> Result<()> {
    let tdir = data.join("terrain_demo");
    // будівельний майданчик посеред поля за ~1,5 км від кінця дороги
    let site = LatLon::new(49.790, 30.128);
    let mut w = load_world(
        &data.join("roads_demo.geojson"),
        Some(&data.join("hazards_demo.geojson")),
        Some(&data.join("dem_demo.asc")),
        from,
        &[from, site],
    )?;
    w.attach(
        &MapExtras {
            terrain: Some(tdir.clone()),
            obstacles: Some(tdir.join("obstacles_demo.geojson")),
            overhead_marks: Some(tdir.join("overhead_marks_demo.geojson")),
            community: false,
        },
        &[from, site],
    )?;
    let route = plan_route(&w, s, j, from, site)?;
    print_route(ui, &route);
    let dir = out.join("terrain");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("marshrut_do_maidanchyka.geojson"),
        serde_json::to_string_pretty(&route_geojson(&route))?,
    )?;
    std::fs::write(
        dir.join("skhema_do_maidanchyka.svg"),
        ot_documents::svg::route_svg(&route, Some(&w.hazards)),
    )?;
    writeln!(
        rep,
        "\n## Місцевість із супутника (демо)\n\nМаршрут до майданчика посеред поля: {:.1} км дорогами. Дані місцевості вигадані, у форматі ESA WorldCover і JRC.\n",
        route.length_m / 1000.0
    )
    .ok();
    for st in route.structures.iter().filter(|st| {
        st.kind.contains("крони") || st.kind.contains("сітка") || st.kind == ot_routing::CHANGED
    }) {
        writeln!(rep, "- {} ({}): {}", st.kind, st.road, st.detail).ok();
    }
    for wmsg in route.warnings.iter().filter(|w| {
        w.contains("узбіччя")
            || w.contains("під водою")
            || w.contains("крони")
            || w.contains("сітк")
            || w.contains("Sentinel-2")
    }) {
        writeln!(rep, "- {wmsg}").ok();
    }
    for a in &route.access {
        writeln!(
            rep,
            "\nПід'їзд поза дорогою ({}): {:.0} м, лише умовно. Місцевість: {}. Умови: {}.\n",
            a.label,
            a.length_m,
            a.by_terrain
                .iter()
                .map(|(k, v)| format!("{k} {v:.0} м"))
                .collect::<Vec<_>>()
                .join(", "),
            a.conditions.join("; ")
        )
        .ok();
    }
    if let Some(t) = &route.terrain {
        writeln!(rep, "Чого на супутникових даних не видно:\n").ok();
        for l in &t.limits {
            writeln!(rep, "- {l}").ok();
        }
    }
    Ok(())
}

/// Маршрут і навігація на справжніх даних з `oversize maps fetch` / `maps import`.
fn real_section(
    ui: &Ui,
    dir: &Path,
    s: &Shipment,
    j: &ot_rules::Jurisdiction,
    out: &Path,
    rep: &mut String,
) -> Result<()> {
    let roads = dir.join("kyiv/roads.geojson");
    let landmarks = dir.join("kyiv/landmarks.geojson");
    let dem = dir.join("dem/copernicus");
    let dem = dem.is_dir().then_some(dem);
    let real_out = out.join("real");
    std::fs::create_dir_all(&real_out)?;
    writeln!(rep, "\n## Справжні карти\n").ok();
    // база в Києві → Біла Церква (координати центрів міст)
    let from = LatLon::new(50.4501, 30.5234);
    let to = LatLon::new(49.7968, 30.1311);
    let route_file = if roads.exists() {
        let mut w = load_world(&roads, None, dem.as_deref(), from, &[from, to])?;
        if dir.join("landcover").is_dir() {
            let obstacles = dir.join("kyiv/terrain.geojson");
            w.attach(
                &MapExtras {
                    terrain: Some(dir.to_path_buf()),
                    obstacles: obstacles.exists().then_some(obstacles),
                    overhead_marks: None,
                    community: false,
                },
                &[from, to],
            )?;
        }
        println!("Доріг OSM у графі: {} ребер", w.roads.edges.len());
        let route = plan_route(&w, s, j, from, to)?;
        print_route(ui, &route);
        let f = real_out.join("marshrut_osm.geojson");
        std::fs::write(&f, serde_json::to_string_pretty(&route_geojson(&route))?)?;
        std::fs::write(
            real_out.join("skhema_marshrutu_osm.svg"),
            ot_documents::svg::route_svg(&route, Some(&w.hazards)),
        )?;
        writeln!(
            rep,
            "Маршрут Київ → Біла Церква за OpenStreetMap: {:.1} км, споруд на шляху {}, попереджень {}. {}\n",
            route.length_m / 1000.0,
            route.structures.len(),
            route.warnings.len(),
            ot_maps::attribution::OSM_SHORT
        )
        .ok();
        f
    } else {
        println!(
            "Немає {} — спершу `oversize maps fetch` і `oversize maps import`; навігацію перевіряю вздовж демо-маршруту",
            roads.display()
        );
        writeln!(rep, "Дороги OSM ще не імпортовано; навігацію перевірено вздовж демо-маршруту (вигадані дороги) на справжньому рельєфі.\n").ok();
        out.join("marshrut.geojson")
    };
    if dem.is_none() && !landmarks.exists() {
        println!("Немає ні рельєфу, ні орієнтирів — навігацію на справжніх даних пропущено");
        return Ok(());
    }
    let lm = landmarks.exists().then_some(landmarks.as_path());
    let r = cmd_localize_route(
        &route_file,
        lm,
        dem.as_deref(),
        &ot_localization::route_sim::RouteSimOptions {
            max_length_m: 30_000.0,
            seed: 7,
            ..Default::default()
        },
        false,
    )?;
    writeln!(
        rep,
        "Навігація без GPS уздовж {:.0} км маршруту (рельєф: {}; орієнтири: {}; датчики симульовані): похибка в кінці {:.1} м проти {:.1} м лише за одометрією, найбільша {:.1} м; звірок з рельєфом {}, з орієнтирами {}; підмінених фіксів GNSS прийнято: {}.\n",
        r.length_m / 1000.0,
        if dem.is_some() { ot_maps::attribution::COPERNICUS_DEM_SHORT } else { "немає" },
        if lm.is_some() { ot_maps::attribution::OSM_SHORT } else { "немає" },
        r.final_error_fused_m,
        r.final_error_odometry_only_m,
        r.max_error_fused_m,
        r.terrain_fixes,
        r.lidar_fixes,
        r.spoofed_fixes_accepted
    )
    .ok();
    Ok(())
}

fn multimodal_section(data: &Path, out: &Path, rep: &mut String) -> Result<()> {
    let m = data.join("multimodal");
    let args = |allow: bool| crate::multimodal::MmArgs {
        shipment: data.join("shipments/bulldozer_lowbed.json"),
        roads: m.join("roads.geojson"),
        rail: Some(m.join("rail.geojson")),
        water: Some(m.join("water.geojson")),
        terminals: m.join("terminals.geojson"),
        vehicles: m.join("vehicles.json"),
        hazards: None,
        dem: None,
        overhead_marks: Some(m.join("overhead_marks.geojson")),
        mode_obstacles: None,
        rules: None,
        modes_rules: None,
        from: "50.400,30.500".into(),
        to: "49.745,31.470".into(),
        allow_power_line_lift: allow,
        max_terminal_km: 150.0,
        out: Some(out.join(if allow {
            "multimodal_lift"
        } else {
            "multimodal"
        })),
    };
    let c = crate::multimodal::cmd_multimodal(&args(false))?;
    println!("\nТе саме, якщо дозволити підняття дротів власником лінії як окремий крок:");
    let c2 = crate::multimodal::cmd_multimodal(&args(true))?;
    writeln!(
        rep,
        "\n## Дорога, залізниця чи вода (демо, вигадані дані)\n\nБульдозер з бази в Києві до Канева. Дорогами без погоджень не проїхати: {}.\n",
        c.rejected
            .iter()
            .find(|r| r.0 == "Лише дорога")
            .map(|r| r.1.clone())
            .unwrap_or_else(|| "дорожній варіант є".into())
    )
    .ok();
    for (i, o) in c.options.iter().enumerate() {
        writeln!(
            rep,
            "- {}{} — {}, перевантажень {}, місць «заміряти» {}, кроків дозволів {}",
            if c.recommended == Some(i) {
                "**найкращий за оцінкою:** "
            } else {
                ""
            },
            o.label,
            ot_multimodal::report::hours(o.total_hours),
            o.transfers.len(),
            o.unknowns,
            o.permits.items.len()
        )
        .ok();
    }
    if let Some(r) = c2.options.iter().find(|o| o.label == "Лише дорога") {
        writeln!(
            rep,
            "\nЯкщо власник лінії підніме дроти (окремий крок у плані дозволів, місць: {}), дорогою — {}.",
            r.coordinations,
            ot_multimodal::report::hours(r.total_hours)
        )
        .ok();
    }
    writeln!(
        rep,
        "\nПовні звіти: `multimodal/porivnyannya.md`, `multimodal_lift/porivnyannya.md`. Час — оцінка за припущеннями, не норма.\n"
    )
    .ok();
    Ok(())
}
