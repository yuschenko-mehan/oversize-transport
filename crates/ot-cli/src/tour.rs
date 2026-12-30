//! `oversize demo --tour` — самостійний покроковий показ: програма сама проходить робочий цикл
//! (вантаж і автопоїзд → правила країни → маршрут з виключенням зон → план дозволів → чернетки
//! документів → карта → прибирання) на вбудованих тестових даних у тимчасовій теці.
//!
//! Справжні дані користувача не читаються й не змінюються, у мережу нічого не йде, документи
//! не подаються. Наприкінці тимчасова тека видаляється (якщо не попросили `--keep`).

use crate::util::*;
use ot_core::{LatLon, Result, Shipment};
use ot_documents::{build_all, DocContext};
use ot_hazards::MINE_DISCLAIMER;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Вбудовані тестові дані (вигадані), ті самі, що в `data/`.
const ROADS: &str = include_str!("../../../data/roads_demo.geojson");
const HAZARDS: &str = include_str!("../../../data/hazards_demo.geojson");
const DEM: &str = include_str!("../../../data/dem_demo.asc");
const SHIPMENT: &str = include_str!("../../../data/shipments/bulldozer_lowbed.json");

/// Підписи кроків. Тест перевіряє, що демо проходить кожен із них.
pub const STEPS: [&str; 8] = [
    "Підготовка: окрема тимчасова тека з вбудованими тестовими даними",
    "Вантаж і автопоїзд",
    "Правила країни: габарити, маса, потрібні дозволи",
    "Маршрут з повним виключенням небезпечних зон",
    "План дозволів і погоджень",
    "Чернетки документів у тимчасовій теці",
    "Показ на офлайн-карті",
    "Прибирання: видалення всього, що створило демо",
];

pub struct TourOptions {
    /// Пауза між кроками, мс (0 — без пауз).
    pub pause_ms: u64,
    /// Чекати Enter перед кожним кроком (q — вийти з демо).
    pub step: bool,
    /// Не видаляти тимчасову теку наприкінці (щоб відкрити карту й документи).
    pub keep: bool,
    /// Де створити тимчасову теку (за замовчуванням системна тимчасова тека).
    pub dir: Option<PathBuf>,
}

/// Тимчасова тека демо: видаляється й тоді, коли демо обірвалося помилкою чи виходом.
struct Scratch {
    path: PathBuf,
    keep: bool,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn scratch_path(base: Option<&Path>) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let name = format!("oversize-demo-{}-{nanos}", std::process::id());
    base.map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir)
        .join(name)
}

enum Go {
    On,
    Quit,
}

fn header(n: usize, o: &TourOptions) -> Go {
    if o.step {
        print!("\n[Enter — далі, q — вийти з демо] ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        if line.trim().eq_ignore_ascii_case("q") {
            return Go::Quit;
        }
    } else if n > 1 && o.pause_ms > 0 {
        std::thread::sleep(Duration::from_millis(o.pause_ms));
    }
    println!("\n━━ Крок {n} з {}: {} ━━", STEPS.len(), STEPS[n - 1]);
    Go::On
}

fn cmd(s: &str) {
    println!("  Людина зробила б те саме командою:\n    $ {s}");
}

pub fn run(ui: &Ui, o: &TourOptions) -> Result<()> {
    println!("ДЕМО-РЕЖИМ: програма сама покаже повний цикл роботи на вигаданих тестових даних.");
    println!(
        "Ваші файли й дані не чіпаються, у мережу нічого не надсилається, документи не подаються."
    );

    macro_rules! step {
        ($n:expr) => {
            if let Go::Quit = header($n, o) {
                println!("\nВихід із демо. Тимчасова тека видаляється.");
                return Ok(());
            }
        };
    }

    // 1. Тимчасова тека
    step!(1);
    let scratch = Scratch {
        path: scratch_path(o.dir.as_deref()),
        keep: o.keep,
    };
    let tmp = scratch.path.clone();
    let data = tmp.join("data");
    std::fs::create_dir_all(data.join("shipments"))?;
    let roads_p = data.join("roads_demo.geojson");
    let hazards_p = data.join("hazards_demo.geojson");
    let dem_p = data.join("dem_demo.asc");
    let ship_p = data.join("shipments/bulldozer_lowbed.json");
    std::fs::write(&roads_p, ROADS)?;
    std::fs::write(&hazards_p, HAZARDS)?;
    std::fs::write(&dem_p, DEM)?;
    std::fs::write(&ship_p, SHIPMENT)?;
    println!("  Тимчасова тека демо: {}", tmp.display());
    println!(
        "  Записано 4 вбудовані файли: дороги, небезпечні зони (вигадані), рельєф, перевезення."
    );

    // 2. Вантаж
    step!(2);
    cmd("oversize assess --shipment data/shipments/bulldozer_lowbed.json");
    let s = Shipment::load(&ship_p)?;
    let (c, v) = (&s.cargo, &s.convoy);
    println!("  Перевезення: {}", s.id);
    println!(
        "  Вантаж: {} — {:.2} × {:.2} × {:.2} м, {:.1} т",
        c.description, c.length_m, c.width_m, c.height_m, c.mass_t
    );
    println!(
        "  Автопоїзд: {}{} — {:.2} × {:.2} × {:.2} м, {:.1} т, осей: {}",
        v.tractor,
        v.trailer
            .as_deref()
            .map(|t| format!(" + {t}"))
            .unwrap_or_default(),
        v.length_m,
        v.width_m,
        v.height_m,
        v.gross_mass_t,
        v.axles.len()
    );
    for i in v.sanity_issues() {
        println!("  ! {i}");
    }

    // 3. Правила
    step!(3);
    let ua = load_rules(&s.jurisdiction)?.remove(0);
    let pre = assess_with_route(&ua, &s, None);
    print_assessment(ui, &ua, &pre);
    println!("  Правила країни — чернетки для перевірки, з джерелами; не офіційні бланки.");

    // 4. Маршрут
    step!(4);
    cmd("oversize route --shipment data/shipments/bulldozer_lowbed.json --roads data/roads_demo.geojson --hazards data/hazards_demo.geojson --dem data/dem_demo.asc --from 50.400,30.500 --to 49.800,30.110 --out out/route");
    let from = LatLon::new(50.400, 30.500);
    let to = LatLon::new(49.800, 30.110);
    let w = load_world(&roads_p, Some(&hazards_p), Some(&dem_p), from, &[from, to])?;
    println!(
        "  Небезпечних зон у даних: {} (вибухонебезпечних: {}) — вони лише повністю виключаються, з буфером.",
        w.hazards.zones.len(),
        w.hazards.explosive_zone_count()
    );
    let route = plan_route(&w, &s, &ua, from, to)?;
    print_route(ui, &route);
    if !route.warnings.iter().any(|w| w.contains(MINE_DISCLAIMER)) {
        println!("  ⚠ {MINE_DISCLAIMER}");
    }
    let a = assess_with_route(&ua, &s, Some(&route));

    // 5. Дозволи
    step!(5);
    let plan = ot_publicist::plan(&[(&ua, &a)]);
    for (n, &i) in plan.top3.iter().enumerate() {
        let it = &plan.items[i];
        println!("  Топ-{}: {} — {}", n + 1, it.what, it.next_step);
    }
    println!(
        "  Найраніше перевезення: через ~{} робочих днів після подання",
        plan.earliest_start_working_days
    );
    let plan_p = tmp.join("plan_dozvoliv.md");
    std::fs::write(
        &plan_p,
        plan.to_markdown(&format!("План дозволів і погоджень: {}", s.id)),
    )?;
    println!("  Записано: {}", plan_p.display());

    // 6. Документи
    step!(6);
    cmd("oversize docs --shipment … --roads … --hazards … --from … --to … --out docs");
    let today = today();
    let docs = build_all(&DocContext {
        shipment: &s,
        jurisdiction: &ua,
        assessment: &a,
        route: Some(&route),
        today: &today,
    });
    let docs_dir = tmp.join("docs");
    let files = write_docs(&docs, &docs_dir)?;
    std::fs::write(
        docs_dir.join("skhema_marshrutu.svg"),
        ot_documents::svg::route_svg(&route, Some(&w.hazards)),
    )?;
    for f in &files {
        println!("  чернетка: {}", f.display());
    }
    println!("  Це чернетки: підпис, КЕП і подання до органів — лише людина, не програма.");

    // 7. Карта
    step!(7);
    cmd("oversize view --route out/route/marshrut.geojson --roads … --hazards … --out karta.html");
    let karta = tmp.join("karta.html");
    let src = crate::view::Sources {
        route_geojson: Some(route_geojson(&route)),
        roads: Some(&roads_p),
        hazards: Some(&hazards_p),
        ..Default::default()
    };
    let st = crate::view::write(
        &karta,
        &crate::view::layers(&src, ot_community::now_unix())?,
        &ot_documents::viewer::ViewerOptions {
            title: format!("Демо: {} (вигадані дані)", s.id),
            notices: vec!["Демо-дані вигадані: дороги, зони й споруди не реальні.".into()],
            margin_km: None,
        },
    )?;
    println!(
        "  Офлайн-карта: {} (об'єктів: {}), без інтернету й зовнішніх файлів.",
        karta.display(),
        st.features
    );
    println!("  На карті кнопка «Демо» сама покаже, як нею користуватися (шари, зони, масштаб, маршрут).");
    if !o.keep {
        println!("  Щоб відкрити карту й документи після демо, запустіть з --keep.");
    }

    // 8. Прибирання
    step!(8);
    drop(scratch);
    if o.keep {
        println!("  --keep: тимчасову теку залишено: {}", tmp.display());
        println!("  Видаліть її самі, коли передивитеся.");
    } else if tmp.exists() {
        return Err(ot_core::Error::invalid(format!(
            "не вдалося видалити тимчасову теку {}",
            tmp.display()
        )));
    } else {
        println!("  Тимчасову теку видалено: {}", tmp.display());
        println!("  Стан як до демо: жодних нових файлів поза тимчасовою текою не з'явилося.");
    }
    println!("\nДемо завершено.");
    Ok(())
}
