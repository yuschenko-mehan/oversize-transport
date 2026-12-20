//! `oversize` — командний рядок системи великогабаритних перевезень.

mod demo;
mod util;

use clap::{Parser, Subcommand};
use ot_core::{LatLon, Result};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "oversize",
    version,
    about = "Великогабаритні перевезення: рельєф, маршрут в обхід мінних зон, навігація без GPS, дозволи й документи"
)]
struct Cli {
    /// Мова звітів: uk, en, pl
    #[arg(long, global = true, default_value = "uk")]
    lang: String,
    /// Одиниці: metric або imperial
    #[arg(long, global = true, default_value = "metric")]
    units: String,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Повне демо на прикладних даних (без інтернету й без моделей ШІ)
    Demo {
        #[arg(long, default_value = "data")]
        data: PathBuf,
        #[arg(long, default_value = "out/demo")]
        out: PathBuf,
        /// Файл перевезення (за замовчуванням data/shipments/bulldozer_lowbed.json)
        #[arg(long)]
        shipment: Option<PathBuf>,
    },
    /// Оцінка габаритів і потрібних дозволів
    Assess {
        #[arg(long)]
        shipment: PathBuf,
        /// Код вбудованих правил (UA, PL, GENERIC) або шлях до JSON-файлу правил; можна кілька через кому
        #[arg(long)]
        rules: Option<String>,
    },
    /// Маршрут з урахуванням габаритів і небезпечних зон
    Route {
        #[arg(long)]
        shipment: PathBuf,
        #[arg(long)]
        roads: PathBuf,
        #[arg(long)]
        hazards: Option<PathBuf>,
        #[arg(long)]
        dem: Option<PathBuf>,
        /// Початок: "широта,довгота"
        #[arg(long)]
        from: String,
        /// Кінець: "широта,довгота"
        #[arg(long)]
        to: String,
        /// Куди зберегти маршрут (GeoJSON) і схему (SVG)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Чернетки документів і план дозволів (Публіцист)
    Docs {
        #[arg(long)]
        shipment: PathBuf,
        #[arg(long)]
        roads: PathBuf,
        #[arg(long)]
        hazards: Option<PathBuf>,
        #[arg(long)]
        dem: Option<PathBuf>,
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long, default_value = "out/docs")]
        out: PathBuf,
        /// Юрисдикції за маршрутом через кому (наприклад UA,PL); за замовчуванням з файлу перевезення
        #[arg(long)]
        rules: Option<String>,
        /// Додати машинний переклад документів цією мовою (en, pl, uk)
        #[arg(long)]
        translate_to: Option<String>,
    },
    /// Аналіз хмари точок лідара і кадру камери
    Terrain {
        #[arg(long)]
        cloud: PathBuf,
        /// Кадр камери у форматі PPM (P6)
        #[arg(long)]
        image: Option<PathBuf>,
        /// Шлях у координатах хмари: x0,y0,x1,y1[,...]
        #[arg(long)]
        path: Option<String>,
        /// Перевезення (для габариту коридору)
        #[arg(long)]
        shipment: Option<PathBuf>,
    },
    /// Симуляція навігації з підміною та глушінням GNSS
    LocalizeSim {
        #[arg(long)]
        no_lidar: bool,
        #[arg(long, default_value_t = 5)]
        seed: u64,
    },
    /// Зір: що на кадрі + звірка з картою і висотою під спорудою
    Zir {
        #[arg(long)]
        image: PathBuf,
        /// Висота споруди з карти, м
        #[arg(long)]
        map_height: Option<f64>,
        /// Виміряна лідаром висота, м
        #[arg(long)]
        lidar_height: Option<f64>,
        /// Висота автопоїзда, м
        #[arg(long)]
        convoy_height: f64,
        #[arg(long, default_value_t = 0.1)]
        margin: f64,
    },
    /// Писар: друга думка від ШІ (за замовчуванням лише локально); кілька питань і джерел одночасно
    Pisar {
        /// Питання; можна кілька: --question "..." --question "..."
        #[arg(long = "question")]
        questions: Vec<String>,
        /// Спільний контекст (для --question; до --docs і --route додається в кінець)
        #[arg(long, default_value = "")]
        context: String,
        /// JSON-файл з питаннями: [{"topic": "...", "context": "...", "ask": "..."}]
        #[arg(long)]
        questions_file: Option<PathBuf>,
        /// Тека з документами (.md, .txt): кожен документ — окреме питання зі своїм текстом
        #[arg(long)]
        docs: Option<PathBuf>,
        /// Питання до кожного документа з --docs
        #[arg(
            long,
            default_value = "Перевір документ: чи все узгоджено, чого бракує і що виправити?"
        )]
        docs_ask: String,
        /// GeoJSON маршруту (з команди route чи demo): кожна споруда на шляху — окреме питання
        #[arg(long)]
        route: Option<PathBuf>,
        /// Питання до кожної ділянки з --route
        #[arg(
            long,
            default_value = "Як безпечно пройти цю ділянку з нашим вантажем і що треба погодити?"
        )]
        route_ask: String,
        /// Питати всі джерела водночас і показати відповіді поруч (замість першого, що відповіло)
        #[arg(long)]
        compare: bool,
        /// Скільки задач виконувати одночасно (ліміти джерел діють окремо)
        #[arg(long, default_value_t = ot_ai::pisar_parallel::DEFAULT_WORKERS)]
        parallel: usize,
        /// Куди зберегти зведений звіт (Markdown); без нього звіт друкується
        #[arg(long)]
        report: Option<PathBuf>,
        /// Дозволити хмарні сервіси (OT_OPENAI_URL, OT_OPENAI_MODEL, OT_OPENAI_KEY_ENV) і міст DANTE (OT_DANTE_URL)
        #[arg(long)]
        allow_remote: bool,
        #[arg(long, default_value = "out/pisar")]
        outbox: PathBuf,
    },
    /// Перелік і вміст вбудованих правил країн
    Rules {
        /// Показати правила країни (UA, PL, GENERIC)
        #[arg(long)]
        show: Option<String>,
    },
    /// Записати синтетичні дані датчиків (хмара точок і кадр камери)
    Sample {
        #[arg(long, default_value = "out/sample")]
        out: PathBuf,
    },
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprintln!("Помилка: {e}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let ui = util::Ui::new(&cli.lang, &cli.units);
    match cli.cmd {
        Cmd::Demo {
            data,
            out,
            shipment,
        } => demo::run(&ui, &data, &out, shipment.as_deref()),
        Cmd::Assess { shipment, rules } => util::cmd_assess(&ui, &shipment, rules.as_deref()),
        Cmd::Route {
            shipment,
            roads,
            hazards,
            dem,
            from,
            to,
            out,
        } => util::cmd_route(
            &ui,
            &shipment,
            &roads,
            hazards.as_deref(),
            dem.as_deref(),
            LatLon::parse(&from)?,
            LatLon::parse(&to)?,
            out.as_deref(),
        ),
        Cmd::Docs {
            shipment,
            roads,
            hazards,
            dem,
            from,
            to,
            out,
            rules,
            translate_to,
        } => util::cmd_docs(
            &ui,
            &shipment,
            &roads,
            hazards.as_deref(),
            dem.as_deref(),
            LatLon::parse(&from)?,
            LatLon::parse(&to)?,
            &out,
            rules.as_deref(),
            translate_to.as_deref(),
        ),
        Cmd::Terrain {
            cloud,
            image,
            path,
            shipment,
        } => util::cmd_terrain(
            &cloud,
            image.as_deref(),
            path.as_deref(),
            shipment.as_deref(),
        ),
        Cmd::LocalizeSim { no_lidar, seed } => {
            util::print_sim(&ot_localization::sim::simulate_drive(seed, !no_lidar));
            Ok(())
        }
        Cmd::Zir {
            image,
            map_height,
            lidar_height,
            convoy_height,
            margin,
        } => util::cmd_zir(&image, map_height, lidar_height, convoy_height, margin),
        Cmd::Pisar {
            questions,
            context,
            questions_file,
            docs,
            docs_ask,
            route,
            route_ask,
            compare,
            parallel,
            report,
            allow_remote,
            outbox,
        } => util::cmd_pisar(&util::PisarArgs {
            questions,
            context,
            questions_file,
            docs,
            docs_ask,
            route,
            route_ask,
            compare,
            parallel,
            report,
            allow_remote,
            outbox,
        }),
        Cmd::Rules { show } => util::cmd_rules(show.as_deref()),
        Cmd::Sample { out } => util::cmd_sample(&out),
    }
}
