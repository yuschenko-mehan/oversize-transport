//! `oversize` — командний рядок системи великогабаритних перевезень.

mod community;
mod demo;
mod maps;
mod multimodal;
mod tour;
mod util;
mod view;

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
enum MapsCmd {
    /// Завантажити витяг OpenStreetMap для України (Geofabrik), тайли Copernicus DEM GLO-30 і супутникові
    /// карти покриву (ESA WorldCover 10 м) та води (JRC Global Surface Water) для ділянки
    Fetch {
        /// Ділянка: kyiv (Київщина) або "південь,захід,північ,схід"
        #[arg(long, default_value = "kyiv")]
        area: String,
        /// Куди зберегти (за замовчуванням OT_DATA_DIR або data/real)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Лише рельєф
        #[arg(long)]
        dem_only: bool,
        /// Лише OpenStreetMap
        #[arg(long)]
        osm_only: bool,
        /// Лише супутникові карти покриву й води (без OSM і рельєфу)
        #[arg(long)]
        satellite_only: bool,
        /// Без супутникових карт покриву й води
        #[arg(long)]
        no_satellite: bool,
        /// Завантажити знову, навіть якщо файл уже є
        #[arg(long)]
        force: bool,
    },
    /// Імпортувати OpenStreetMap (.osm.pbf або .osm) у roads.geojson, landmarks.geojson і terrain.geojson
    /// (рови, насипи, окопи, болота) для ділянки
    Import {
        #[arg(long)]
        osm: PathBuf,
        #[arg(long, default_value = "kyiv")]
        area: String,
        #[arg(long)]
        out: PathBuf,
        /// Класи доріг через кому (за замовчуванням усе, чим може проїхати вантажівка)
        #[arg(long)]
        classes: Option<String>,
        /// Назва області для всіх доріг (замість меж з OSM)
        #[arg(long)]
        region: Option<String>,
        /// Не визначати області з меж OSM (швидше: один прохід файлу)
        #[arg(long)]
        no_regions: bool,
        /// Не збирати орієнтири для лідара
        #[arg(long)]
        no_landmarks: bool,
    },
    /// Свіжі знімки Sentinel-2 (безкоштовно, без облікового запису) і пошук змін після 2021 року:
    /// вирубки, пожежі, знищена рослинність на луках, нова вода, спущені водойми
    Changes {
        #[arg(long, default_value = "kyiv")]
        area: String,
        /// Тека даних (має містити landcover/ після `maps fetch`)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Тайли Sentinel-2 через кому (напр. 36UUA); за замовчуванням усі для ділянки
        #[arg(long)]
        tiles: Option<String>,
        /// Рік знімка «до» (рік карти покриву)
        #[arg(long, default_value_t = 2021)]
        before: i32,
        /// Рік знімка «після»
        #[arg(long, default_value_t = 2025)]
        after: i32,
        /// Місяці, з яких брати безхмарний знімок (той самий сезон в обох роках)
        #[arg(long, default_value = "6,7,8")]
        months: String,
        /// Не видаляти завантажені канали (≈ 180 МБ на знімок)
        #[arg(long)]
        keep_scenes: bool,
        #[arg(long)]
        force: bool,
    },
    /// Що в точках за супутниковими даними (покрив, вода, вологість) і чи можна туди з'їхати з дороги
    TerrainProbe {
        /// Тека даних з landcover/, water/, moisture/ (як після `maps fetch`)
        #[arg(long)]
        terrain: PathBuf,
        /// Рови, насипи, окопи з OSM (terrain.geojson після `maps import`)
        #[arg(long)]
        obstacles: Option<PathBuf>,
        #[arg(long = "at", required = true)]
        at: Vec<String>,
    },
    /// Імпортувати з OpenStreetMap залізниці, судноплавні водні шляхи й кандидатів на перевантаження
    /// (станції, порти, крани) у rail.geojson, water.geojson і terminals_osm.geojson, з перетинами ЛЕП і мостів
    ImportModes {
        #[arg(long)]
        osm: PathBuf,
        #[arg(long, default_value = "kyiv")]
        area: String,
        #[arg(long)]
        out: PathBuf,
        /// Усі річки, а не лише позначені як судноплавні (CEMT, ship=yes, maxdraught, фарватер)
        #[arg(long)]
        all_rivers: bool,
    },
    /// Висота рельєфу в точках: перевірка завантажених тайлів
    DemProbe {
        #[arg(long)]
        dem: PathBuf,
        /// Точки "широта,довгота"; можна кілька
        #[arg(long = "at", required = true)]
        at: Vec<String>,
    },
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
        /// Тека справжніх карт з `oversize maps fetch/import` (наприклад data/real):
        /// додає маршрут і навігацію на справжніх даних, якщо вони там є
        #[arg(long)]
        real: Option<PathBuf>,
        /// Самостійний покроковий показ (демо-режим): програма сама проходить цикл на вбудованих
        /// тестових даних у тимчасовій теці й наприкінці її видаляє; --data/--out тоді не потрібні
        #[arg(long)]
        tour: bool,
        /// Для --tour: пауза між кроками, мс
        #[arg(long, default_value_t = 1500)]
        pause_ms: u64,
        /// Для --tour: чекати Enter перед кожним кроком (q — вийти)
        #[arg(long)]
        step: bool,
        /// Для --tour: не видаляти тимчасову теку (щоб відкрити карту й чернетки)
        #[arg(long)]
        keep: bool,
        /// Для --tour: де створити тимчасову теку (за замовчуванням системна тимчасова тека)
        #[arg(long)]
        tour_dir: Option<PathBuf>,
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
        #[command(flatten)]
        extras: util::MapExtras,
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
        #[command(flatten)]
        extras: util::MapExtras,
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
    /// Симуляція навігації з підміною та глушінням GNSS; з --route — уздовж справжнього маршруту з карти
    LocalizeSim {
        #[arg(long)]
        no_lidar: bool,
        #[arg(long, default_value_t = 5)]
        seed: u64,
        /// GeoJSON маршруту (з команди route): поїздка вздовж нього
        #[arg(long)]
        route: Option<PathBuf>,
        /// Орієнтири для лідара (landmarks.geojson з maps import)
        #[arg(long)]
        landmarks: Option<PathBuf>,
        /// Рельєф: файл (.tif, .asc) або тека тайлів Copernicus
        #[arg(long)]
        dem: Option<PathBuf>,
        /// Скільки кілометрів маршруту проїхати
        #[arg(long, default_value_t = 15.0)]
        length_km: f64,
        /// Кілька супутникових систем (GPS, ГЛОНАСС, Galileo, BeiDou) звіряються між собою; підміна б'є по GPS
        #[arg(long)]
        multi_gnss: bool,
        /// З --multi-gnss: підміняти всі системи узгоджено
        #[arg(long)]
        spoof_all: bool,
        /// Орієнтування за Wi-Fi і вишками мобільного зв'язку (симульованими вздовж маршруту)
        #[arg(long)]
        radio: bool,
        /// Проїхати маршрут туди й назад (на зворотному шляху вивчені точки Wi-Fi допомагають)
        #[arg(long)]
        round_trip: bool,
    },
    /// Перевірка журналу GNSS-приймача (NMEA GGA): чи узгоджені GPS, ГЛОНАСС, Galileo, BeiDou між собою
    GnssCheck {
        /// Файл з рядками NMEA (приймач налаштований видавати окремі рішення систем: GPGGA, GLGGA, GAGGA, GBGGA)
        #[arg(long)]
        nmea: PathBuf,
        /// Наскільки системи можуть розходитися, м
        #[arg(long, default_value_t = 15.0)]
        agree_m: f64,
    },
    /// Справжні офлайн-карти: завантаження OpenStreetMap і рельєфу Copernicus, імпорт, перевірка
    Maps {
        #[command(subcommand)]
        cmd: MapsCmd,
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
    /// Спільні позначки водіїв (аварії, перешкоди, мости, сітки, гілки) і профілі рацій
    Community {
        /// Тека сховища (за замовчуванням OT_COMMUNITY_DIR або <OT_DATA_DIR>/community)
        #[arg(long, global = true)]
        dir: Option<PathBuf>,
        #[command(subcommand)]
        cmd: community::CommunityCmd,
    },
    /// Порівняння варіантів: лише дорога, через залізницю, через воду, змішаний — з перевантаженнями,
    /// перешкодами над шляхом (ЛЕП, контактна мережа, сітки, крони, мости) і планом дозволів для кожного
    Multimodal {
        #[arg(long)]
        shipment: PathBuf,
        #[arg(long)]
        roads: PathBuf,
        /// Залізниця (GeoJSON, наприклад rail.geojson з `maps import-modes`)
        #[arg(long)]
        rail: Option<PathBuf>,
        /// Водні шляхи (GeoJSON)
        #[arg(long)]
        water: Option<PathBuf>,
        /// Точки перевантаження (GeoJSON з кранами й рампами)
        #[arg(long)]
        terminals: PathBuf,
        /// Вагони й судна з паспортними даними (JSON)
        #[arg(long)]
        vehicles: PathBuf,
        #[arg(long)]
        hazards: Option<PathBuf>,
        #[arg(long)]
        dem: Option<PathBuf>,
        /// Позначки над дорогою: сітки, крони (як у `route --overhead-marks`)
        #[arg(long)]
        overhead_marks: Option<PathBuf>,
        /// Заміряні перешкоди над коліями й водою: ЛЕП, кабелі, мости (точки або лінії з kind, height_m)
        #[arg(long)]
        mode_obstacles: Option<PathBuf>,
        /// Дорожні правила (UA, PL, GENERIC або файл); за замовчуванням — з файлу перевезення
        #[arg(long)]
        rules: Option<String>,
        /// Правила залізниці, води й перешкод (UA, PL, GENERIC або файл)
        #[arg(long)]
        modes_rules: Option<String>,
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        /// Планувати проїзд під дротами, нижчими за потрібне, з окремим кроком «підняти чи відключити» у власника
        #[arg(long)]
        allow_power_line_lift: bool,
        /// Точки перевантаження шукати в межах стількох км від початку й кінця
        #[arg(long, default_value_t = 150.0)]
        max_terminal_km: f64,
        /// Тека для звіту porivnyannya.md і varianty.geojson
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Перелік і вміст вбудованих правил країн
    Rules {
        /// Показати правила країни (UA, PL, GENERIC)
        #[arg(long)]
        show: Option<String>,
    },
    /// Офлайн-карта: маршрут, дороги, небезпечні зони, позначки водіїв в одному HTML-файлі без інтернету
    View {
        /// Маршрут (GeoJSON з `oversize route --out`)
        #[arg(long)]
        route: Option<PathBuf>,
        /// Дороги (roads.geojson з `maps import` чи демо)
        #[arg(long)]
        roads: Option<PathBuf>,
        /// Небезпечні зони (GeoJSON)
        #[arg(long)]
        hazards: Option<PathBuf>,
        /// Перешкоди поза дорогою (terrain.geojson з `maps import`)
        #[arg(long)]
        terrain: Option<PathBuf>,
        /// Орієнтири (landmarks.geojson з `maps import`)
        #[arg(long)]
        landmarks: Option<PathBuf>,
        /// Показати позначки водіїв зі сховища спільноти
        #[arg(long)]
        community: bool,
        /// Тека сховища спільноти (за замовчуванням як у `oversize community`)
        #[arg(long)]
        community_dir: Option<PathBuf>,
        /// Запас навколо маршруту, км (дороги далі відкидаються); 0 — не обрізати
        #[arg(long, default_value_t = 5.0)]
        margin_km: f64,
        #[arg(long, default_value = "Маршрут негабариту")]
        title: String,
        #[arg(long, default_value = "out/karta.html")]
        out: PathBuf,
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
            real,
            tour,
            pause_ms,
            step,
            keep,
            tour_dir,
        } => {
            if tour {
                tour::run(
                    &ui,
                    &tour::TourOptions {
                        pause_ms,
                        step,
                        keep,
                        dir: tour_dir,
                    },
                )
            } else {
                demo::run(&ui, &data, &out, shipment.as_deref(), real.as_deref())
            }
        }
        Cmd::Assess { shipment, rules } => util::cmd_assess(&ui, &shipment, rules.as_deref()),
        Cmd::Route {
            shipment,
            roads,
            hazards,
            dem,
            from,
            to,
            out,
            extras,
        } => util::cmd_route(
            &ui,
            &shipment,
            &roads,
            hazards.as_deref(),
            dem.as_deref(),
            LatLon::parse(&from)?,
            LatLon::parse(&to)?,
            out.as_deref(),
            &extras,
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
            extras,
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
            &extras,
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
        Cmd::LocalizeSim {
            no_lidar,
            seed,
            route,
            landmarks,
            dem,
            length_km,
            multi_gnss,
            spoof_all,
            radio,
            round_trip,
        } => match route {
            Some(r) => util::cmd_localize_route(
                &r,
                if no_lidar { None } else { landmarks.as_deref() },
                dem.as_deref(),
                &ot_localization::route_sim::RouteSimOptions {
                    max_length_m: length_km * 1000.0,
                    seed,
                    multi_gnss,
                    spoof_all_systems: spoof_all,
                    radio,
                    ..Default::default()
                },
                round_trip,
            )
            .map(|_| ()),
            None => {
                util::print_sim(&ot_localization::sim::simulate_drive(seed, !no_lidar));
                Ok(())
            }
        },
        Cmd::Maps { cmd } => run_maps(cmd),
        Cmd::GnssCheck { nmea, agree_m } => util::cmd_gnss_check(&nmea, agree_m),
        Cmd::Community { dir, cmd } => {
            community::run(cmd, &dir.unwrap_or_else(community::default_dir))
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
        Cmd::Multimodal {
            shipment,
            roads,
            rail,
            water,
            terminals,
            vehicles,
            hazards,
            dem,
            overhead_marks,
            mode_obstacles,
            rules,
            modes_rules,
            from,
            to,
            allow_power_line_lift,
            max_terminal_km,
            out,
        } => multimodal::cmd_multimodal(&multimodal::MmArgs {
            shipment,
            roads,
            rail,
            water,
            terminals,
            vehicles,
            hazards,
            dem,
            overhead_marks,
            mode_obstacles,
            rules,
            modes_rules,
            from,
            to,
            allow_power_line_lift,
            max_terminal_km,
            out,
        })
        .map(|_| ()),
        Cmd::Rules { show } => util::cmd_rules(show.as_deref()),
        Cmd::Sample { out } => util::cmd_sample(&out),
        Cmd::View {
            route,
            roads,
            hazards,
            terrain,
            landmarks,
            community,
            community_dir,
            margin_km,
            title,
            out,
        } => {
            let cdir = community.then(|| community_dir.unwrap_or_else(community::default_dir));
            let src = view::Sources {
                route: route.as_deref(),
                roads: roads.as_deref(),
                hazards: hazards.as_deref(),
                terrain: terrain.as_deref(),
                landmarks: landmarks.as_deref(),
                community: cdir.as_deref(),
                ..Default::default()
            };
            let layers = view::layers(&src, ot_community::now_unix())?;
            let o = ot_documents::viewer::ViewerOptions {
                title,
                notices: view::community_notice(&src),
                margin_km: (margin_km > 0.0).then_some(margin_km),
            };
            let st = view::write(&out, &layers, &o)?;
            println!(
                "Карта: {} (об'єктів {}, відкинуто далеко від маршруту {}). Відкривається в браузері без інтернету.",
                out.display(),
                st.features,
                st.clipped
            );
            Ok(())
        }
    }
}

fn run_maps(cmd: MapsCmd) -> Result<()> {
    use ot_maps::BBox;
    match cmd {
        MapsCmd::Fetch {
            area,
            dir,
            dem_only,
            osm_only,
            satellite_only,
            no_satellite,
            force,
        } => maps::cmd_fetch(
            &BBox::named_or_parse(&area)?,
            &dir.unwrap_or_else(maps::default_data_dir),
            !dem_only && !satellite_only,
            !osm_only && !satellite_only,
            satellite_only || !(dem_only || osm_only || no_satellite),
            force,
        ),
        MapsCmd::Changes {
            area,
            dir,
            tiles,
            before,
            after,
            months,
            keep_scenes,
            force,
        } => {
            let months = months
                .split(',')
                .map(|m| {
                    m.trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|m| (1..=12).contains(m))
                        .ok_or_else(|| ot_core::Error::invalid("місяці: числа 1–12 через кому"))
                })
                .collect::<Result<Vec<_>>>()?;
            maps::cmd_changes(
                &BBox::named_or_parse(&area)?,
                &dir.unwrap_or_else(maps::default_data_dir),
                tiles.as_deref(),
                before,
                after,
                &months,
                keep_scenes,
                force,
            )
        }
        MapsCmd::TerrainProbe {
            terrain,
            obstacles,
            at,
        } => {
            let pts = at
                .iter()
                .map(|s| LatLon::parse(s))
                .collect::<Result<Vec<_>>>()?;
            maps::cmd_terrain_probe(&terrain, obstacles.as_deref(), &pts)
        }
        MapsCmd::Import {
            osm,
            area,
            out,
            classes,
            region,
            no_regions,
            no_landmarks,
        } => maps::cmd_import(
            &osm,
            &BBox::named_or_parse(&area)?,
            &out,
            classes.as_deref(),
            region,
            no_regions,
            no_landmarks,
        ),
        MapsCmd::ImportModes {
            osm,
            area,
            out,
            all_rivers,
        } => multimodal::cmd_import_modes(&osm, &BBox::named_or_parse(&area)?, &out, all_rivers),
        MapsCmd::DemProbe { dem, at } => {
            let pts = at
                .iter()
                .map(|s| LatLon::parse(s))
                .collect::<Result<Vec<_>>>()?;
            maps::cmd_dem_probe(&dem, &pts)
        }
    }
}
