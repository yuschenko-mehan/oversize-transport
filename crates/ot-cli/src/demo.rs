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

pub fn run(ui: &Ui, data: &Path, out: &Path, shipment: Option<&Path>) -> Result<()> {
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
