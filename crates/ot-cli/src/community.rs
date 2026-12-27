//! `oversize community …` — спільні позначки водіїв і профілі рацій.

use clap::Subcommand;
use ot_community::along::{alerts_along, AlertOptions, COMMUNITY_DISCLAIMER};
use ot_community::group::{decode_code, KeyRing, MAX_SEALED_TTL_S};
use ot_community::identity::{fingerprint, Identity};
use ot_community::kinds::{Measure, ReportKind};
use ot_community::now_unix;
use ot_community::privacy::Draft;
use ot_community::radio::{self, compose_profile, RadioMode};
use ot_community::report::{Verdict, Visibility};
use ot_community::server::{serve, ServeConfig};
use ot_community::store::{Store, KEY_FILE};
use ot_community::sync::{incoming, outgoing, sync_http, Bundle, SyncTarget};
use ot_core::{Error, LatLon, Result, Shipment};
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum CommunityCmd {
    /// Створити ключ і сховище (без мережі)
    Init,
    /// Мій відкритий ключ і відбиток — щоб знайомі додали мене до довірених
    Whoami,
    /// Налаштування приватності (без аргументів — показати)
    Policy {
        /// Явна згода показувати записи всім користувачам
        #[arg(long)]
        public_consent: Option<bool>,
        /// Видимість нових записів: private, group, public
        #[arg(long)]
        default_visibility: Option<String>,
        /// Клітинка загрублення місця для подій, м
        #[arg(long)]
        dynamic_cell_m: Option<u32>,
        /// Клітинка для мостів, дротів, сіток, м
        #[arg(long)]
        static_cell_m: Option<u32>,
        /// Затримка поширення подій, хв
        #[arg(long)]
        delay_min: Option<i64>,
        /// Затримка поширення позначок про споруди, год
        #[arg(long)]
        static_delay_h: Option<i64>,
        /// Випадковий запас до затримки
        #[arg(long)]
        jitter: Option<bool>,
        /// Найбільше публічних записів за добу
        #[arg(long)]
        max_public_per_day: Option<u32>,
        /// GeoJSON з полігонами, де нічого не публікувати (замінює попередні)
        #[arg(long)]
        no_publish_zones: Option<PathBuf>,
    },
    /// Нова позначка (за замовчуванням лише на цьому пристрої)
    Report {
        /// Вид: accident, obstacle, low_clearance, low_wires, overhead_net, overhanging_trees, narrow_passage,
        /// weight_limit, road_works, road_closed, flooding, bad_surface, explosive_suspected (або українською)
        #[arg(long)]
        kind: String,
        /// Місце: "широта,довгота"
        #[arg(long)]
        at: String,
        /// Виміряна висота проїзду, м
        #[arg(long)]
        height: Option<f64>,
        /// Виміряна ширина проїзду, м
        #[arg(long)]
        width: Option<f64>,
        /// Обмеження маси, т
        #[arg(long)]
        mass: Option<f64>,
        /// Коротка примітка (до 140 символів; не пишіть сюди маршрут чи склад колони)
        #[arg(long)]
        note: Option<String>,
        /// Термін дії, год (за замовчуванням — залежно від виду)
        #[arg(long)]
        ttl_h: Option<f64>,
        /// private, group, public
        #[arg(long)]
        visibility: Option<String>,
        /// Точність власного положення, м
        #[arg(long, default_value_t = 15)]
        accuracy_m: u32,
    },
    /// Підтвердити або спростувати позначку на місці
    Vote {
        /// Перші щонайменше 6 символів ідентифікатора позначки
        #[arg(long)]
        id: String,
        #[arg(long, conflicts_with = "refute")]
        confirm: bool,
        #[arg(long)]
        refute: bool,
        #[arg(long)]
        visibility: Option<String>,
    },
    /// Написати в обговорення позначки (до 280 символів, без точних координат)
    Comment {
        /// Перші щонайменше 6 символів ідентифікатора позначки
        #[arg(long)]
        id: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        visibility: Option<String>,
    },
    /// Позначка з голосами й обговоренням
    Thread {
        #[arg(long)]
        id: String,
    },
    /// Чинні позначки
    List {
        /// Лише поблизу: "широта,довгота"
        #[arg(long)]
        near: Option<String>,
        #[arg(long, default_value_t = 30.0)]
        radius_km: f64,
    },
    /// Попередження з позначок уздовж маршруту (GeoJSON з `oversize route --out`)
    Alerts {
        #[arg(long)]
        route: PathBuf,
        /// Файл перевезення: габарити автопоїзда для порівняння з вимірами водіїв
        #[arg(long)]
        shipment: Option<PathBuf>,
        #[arg(long)]
        height: Option<f64>,
        #[arg(long)]
        width: Option<f64>,
        #[arg(long)]
        mass: Option<f64>,
        #[arg(long, default_value_t = 150.0)]
        corridor_m: f64,
    },
    /// Профіль рації
    Radio {
        #[command(subcommand)]
        cmd: RadioCmd,
    },
    /// Довірені й заблоковані водії
    Trust {
        /// Додати довіреного: відкритий ключ (64 символи з `whoami`)
        #[arg(long)]
        add: Option<String>,
        /// Як підписати довіреного
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        block: Option<String>,
        #[arg(long)]
        unblock: Option<String>,
    },
    /// Ключ своєї групи для наскрізного шифрування
    Group {
        #[command(subcommand)]
        cmd: GroupCmd,
    },
    /// Записати пакет для обміну файлом (флешка, Bluetooth, месенджер)
    Export {
        #[arg(long)]
        out: PathBuf,
        /// group — для своїх, public — лише записи «усім»
        #[arg(long, default_value = "group")]
        channel: String,
        /// Не пересилати чужі записи, лише свої
        #[arg(long)]
        no_forward: bool,
        /// Не запечатувати записи групи ключем групи (лише для водія, у якого ще немає ключа)
        #[arg(long)]
        no_encrypt: bool,
    },
    /// Прийняти пакет із файлу
    Import {
        file: PathBuf,
        #[arg(long, default_value = "group")]
        channel: String,
    },
    /// Синхронізація із сервером групи чи публічним ретранслятором
    Sync {
        #[arg(long)]
        url: String,
        /// Пароль групи (або змінна OT_COMMUNITY_TOKEN)
        #[arg(long)]
        token: Option<String>,
        #[arg(long, default_value = "group")]
        channel: String,
        #[arg(long)]
        no_forward: bool,
    },
    /// Запустити сервер групи (наприклад, на ноутбуці в колоні) або публічний ретранслятор
    Serve {
        #[arg(long, default_value = "127.0.0.1:8787")]
        listen: String,
        /// Файл стану сервера
        #[arg(long)]
        state: Option<PathBuf>,
        #[arg(long, default_value = "group")]
        channel: String,
        /// Пароль групи (або змінна OT_COMMUNITY_TOKEN); без нього програма створить випадковий і покаже його
        #[arg(long)]
        token: Option<String>,
        /// Приймати записи «своя група» лише запечатаними ключем групи (сервер їх не читає)
        #[arg(long)]
        sealed_only: bool,
    },
}

#[derive(Subcommand)]
pub enum GroupCmd {
    /// Створити ключ нової групи (код передати водіям лише особисто)
    New {
        /// Назва групи, лише на цьому пристрої
        #[arg(long, default_value = "колона")]
        name: String,
    },
    /// Приєднатися до групи за кодом otg1-… (без коду — прочитати його з клавіатури, щоб не лишився в історії команд)
    Join {
        code: Option<String>,
        #[arg(long, default_value = "група")]
        name: String,
    },
    /// Ключі груп на цьому пристрої
    List,
    /// Показати код активного ключа, щоб додати нового водія
    Code,
    /// Новий ключ після виходу учасника: новий код — лише тим, хто лишився
    Rotate,
    /// Прибрати ключ (записи, запечатані ним, більше не прочитаються)
    Forget {
        /// Перші щонайменше 4 символи ідентифікатора ключа
        id: String,
    },
}

#[derive(Subcommand)]
pub enum RadioCmd {
    /// Задати свій профіль
    Set {
        #[arg(long)]
        callsign: String,
        /// Частота, МГц
        #[arg(long, conflicts_with_all = ["cb", "pmr"])]
        freq: Option<String>,
        /// Канал CB 1–40 (європейська сітка)
        #[arg(long, conflicts_with = "pmr")]
        cb: Option<u8>,
        /// Канал PMR446 1–16
        #[arg(long)]
        pmr: Option<u8>,
        /// AM, FM, USB, LSB, DMR, digital (для CB за замовчуванням AM, інакше FM)
        #[arg(long)]
        mode: Option<String>,
        /// Тон CTCSS, Гц
        #[arg(long)]
        ctcss: Option<f64>,
        /// Назва каналу групи
        #[arg(long)]
        channel: Option<String>,
        /// Грубий регіон («Київщина») — точного місця профіль не містить
        #[arg(long)]
        region: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// private, group, public
        #[arg(long, default_value = "private")]
        visibility: String,
        /// Скільки діб діє профіль (до 30)
        #[arg(long, default_value_t = 7)]
        days: i64,
    },
    /// Показати свій профіль
    Show,
    /// Рації інших водіїв, які поділилися профілем
    List,
    /// Прибрати свій профіль
    Clear,
}

/// Тека спільноти: `OT_COMMUNITY_DIR` або `<тека карт>/community` (поза git).
pub fn default_dir() -> PathBuf {
    std::env::var_os("OT_COMMUNITY_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::maps::default_data_dir().join("community"))
}

fn open(dir: &Path) -> Result<(Identity, Store)> {
    let (id, created) = Identity::load_or_create(&dir.join(KEY_FILE))?;
    if created {
        println!("Створено новий ключ: {}", fingerprint(&id.author()));
    }
    let mut store = Store::load(dir)?;
    store.prune(now_unix());
    Ok((id, store))
}

fn ring(dir: &Path) -> Result<KeyRing> {
    let mut r = KeyRing::load(dir)?;
    if r.drop_retired(MAX_SEALED_TTL_S, now_unix()) > 0 {
        r.save(dir)?;
    }
    Ok(r)
}

fn print_code(code: &str) {
    println!("Код ключа групи (передайте лише особисто: QR, папірець, особисте повідомлення; не в загальний чат):");
    println!("  {code}");
    println!(
        "Хто має цей код, читає всі записи групи. Якщо код потрапив до чужих — `group rotate`."
    );
}

fn run_group(cmd: GroupCmd, dir: &Path, now: i64) -> Result<()> {
    let mut r = ring(dir)?;
    match cmd {
        GroupCmd::New { name } => {
            let k = r.create(&name, now)?.clone();
            r.save(dir)?;
            println!("Нова група «{}», ключ {}.", k.name, k.id);
            print_code(&k.code()?);
        }
        GroupCmd::Join { code, name } => {
            let code = match code {
                Some(c) => c,
                None => {
                    println!("Введіть код otg1-… і натисніть Enter:");
                    let mut s = String::new();
                    std::io::stdin().read_line(&mut s)?;
                    s
                }
            };
            let k = r.add(decode_code(&code)?, &name, now).clone();
            r.save(dir)?;
            println!(
                "Приєднано до групи «{}», ключ {}. Записи групи тепер запечатуються ним.",
                k.name, k.id
            );
        }
        GroupCmd::List => {
            if r.keys.is_empty() {
                println!("Ключів групи немає. Записи групи йдуть відкритим текстом: `group new` або `group join`.");
            }
            for k in &r.keys {
                println!(
                    "  {} «{}» — {}",
                    k.id,
                    k.name,
                    match k.retired_at {
                        None => "активний: ним запечатуються нові записи".to_string(),
                        Some(t) => format!("замінений {}, лише читає старі записи", ago(now, t)),
                    }
                );
            }
        }
        GroupCmd::Code => {
            let k = r
                .active()
                .ok_or_else(|| Error::invalid("немає ключа групи: `group new` або `group join`"))?;
            print_code(&k.code()?);
        }
        GroupCmd::Rotate => {
            let k = r.rotate(now)?.clone();
            r.save(dir)?;
            println!(
                "Новий ключ {} для «{}». Старий ще читає вже отримане.",
                k.id, k.name
            );
            print_code(&k.code()?);
        }
        GroupCmd::Forget { id } => {
            let k = r.forget(&id)?;
            r.save(dir)?;
            println!("Ключ {} «{}» прибрано з цього пристрою.", k.id, k.name);
        }
    }
    Ok(())
}

fn vis(s: Option<&str>) -> Result<Option<Visibility>> {
    s.map(Visibility::parse).transpose()
}

fn token(t: Option<String>) -> Option<String> {
    t.or_else(|| std::env::var("OT_COMMUNITY_TOKEN").ok())
        .filter(|t| !t.is_empty())
}

fn cm(m: f64, what: &str) -> Result<u32> {
    if !(0.5..=200.0).contains(&m) {
        return Err(Error::invalid(format!(
            "{what}: неправдоподібне значення {m}"
        )));
    }
    Ok((m * 100.0).round() as u32)
}

fn ago(now: i64, t: i64) -> String {
    let d = (now - t).max(0);
    if d < 3600 {
        format!("{} хв тому", d / 60)
    } else if d < 86_400 {
        format!("{} год тому", d / 3600)
    } else {
        format!("{} дн тому", d / 86_400)
    }
}

fn read_line_geojson(path: &Path) -> Result<Vec<LatLon>> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let features = v["features"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![v.clone()]);
    for f in features {
        let g = if f["type"] == "Feature" {
            &f["geometry"]
        } else {
            &f
        };
        if g["type"] == "LineString" {
            let pts: Vec<LatLon> = g["coordinates"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| Some(LatLon::new(c.get(1)?.as_f64()?, c.get(0)?.as_f64()?)))
                .collect();
            if pts.len() >= 2 {
                return Ok(pts);
            }
        }
    }
    Err(Error::invalid(format!(
        "у {} немає лінії маршруту (LineString)",
        path.display()
    )))
}

fn read_polygons(path: &Path) -> Result<Vec<Vec<LatLon>>> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let ring = |r: &serde_json::Value| -> Vec<LatLon> {
        r.as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some(LatLon::new(c.get(1)?.as_f64()?, c.get(0)?.as_f64()?)))
            .collect()
    };
    let mut out = Vec::new();
    let features = v["features"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![v.clone()]);
    for f in features {
        let g = if f["type"] == "Feature" {
            &f["geometry"]
        } else {
            &f
        };
        match g["type"].as_str() {
            Some("Polygon") => out.extend(g["coordinates"].get(0).map(ring)),
            Some("MultiPolygon") => {
                for p in g["coordinates"].as_array().into_iter().flatten() {
                    out.extend(p.get(0).map(ring));
                }
            }
            _ => {}
        }
    }
    out.retain(|r| r.len() >= 3);
    if out.is_empty() {
        return Err(Error::invalid(format!(
            "у {} немає полігонів",
            path.display()
        )));
    }
    Ok(out)
}

pub fn run(cmd: CommunityCmd, dir: &Path) -> Result<()> {
    let now = now_unix();
    match cmd {
        CommunityCmd::Init => {
            let (id, store) = open(dir)?;
            store.save(dir)?;
            println!("Сховище: {}", dir.display());
            println!("Мій відбиток: {}", fingerprint(&id.author()));
            println!("За замовчуванням усі записи лише на цьому пристрої. Поширення — `--visibility group|public`.");
        }
        CommunityCmd::Whoami => {
            let (id, _) = open(dir)?;
            println!("Відбиток: {}", fingerprint(&id.author()));
            println!(
                "Відкритий ключ (передайте знайомим для `trust --add`): {}",
                id.author()
            );
        }
        CommunityCmd::Policy {
            public_consent,
            default_visibility,
            dynamic_cell_m,
            static_cell_m,
            delay_min,
            static_delay_h,
            jitter,
            max_public_per_day,
            no_publish_zones,
        } => {
            let (_, mut store) = open(dir)?;
            let p = &mut store.policy;
            if let Some(v) = public_consent {
                p.public_consent = v;
            }
            if let Some(v) = vis(default_visibility.as_deref())? {
                p.default_visibility = v;
            }
            if let Some(v) = dynamic_cell_m {
                p.dynamic_cell_m = v.max(100);
            }
            if let Some(v) = static_cell_m {
                p.static_cell_m = v.max(25);
            }
            if let Some(v) = delay_min {
                p.dynamic_delay_s = v.max(0) * 60;
            }
            if let Some(v) = static_delay_h {
                p.static_delay_s = v.max(0) * 3600;
            }
            if let Some(v) = jitter {
                p.jitter = v;
            }
            if let Some(v) = max_public_per_day {
                p.max_public_per_day = v;
            }
            if let Some(f) = no_publish_zones {
                p.no_publish_zones = read_polygons(&f)?;
            }
            store.save(dir)?;
            let p = &store.policy;
            println!("Приватність:");
            println!(
                "  видимість нових записів: {}",
                p.default_visibility.label_uk()
            );
            println!(
                "  згода на публічне поширення: {}",
                if p.public_consent { "так" } else { "ні" }
            );
            println!(
                "  загрублення місця: події {} м, споруди {} м",
                p.dynamic_cell_m, p.static_cell_m
            );
            println!(
                "  затримка: події {} хв, споруди {} год{}",
                p.dynamic_delay_s / 60,
                p.static_delay_s / 3600,
                if p.jitter {
                    " + випадковий запас"
                } else {
                    ""
                }
            );
            println!(
                "  публічних записів за добу не більше: {}",
                p.max_public_per_day
            );
            println!("  зон «не публікувати»: {}", p.no_publish_zones.len());
        }
        CommunityCmd::Report {
            kind,
            at,
            height,
            width,
            mass,
            note,
            ttl_h,
            visibility,
            accuracy_m,
        } => {
            let (id, mut store) = open(dir)?;
            let mut measures = Vec::new();
            if let Some(h) = height {
                measures.push(Measure::HeightCm(cm(h, "висота")?));
            }
            if let Some(w) = width {
                measures.push(Measure::WidthCm(cm(w, "ширина")?));
            }
            if let Some(m) = mass {
                measures.push(Measure::MassKg((m * 1000.0).round() as u32));
            }
            let d = Draft {
                kind: ReportKind::parse(&kind)?,
                at: LatLon::parse(&at)?,
                accuracy_m,
                measures,
                note,
                ttl_s: ttl_h.map(|h| (h * 3600.0).round() as i64),
                visibility: vis(visibility.as_deref())?,
            };
            let (r, notice) = store.add_own_report(&d, &id, now)?;
            store.save(dir)?;
            let b = &r.body;
            println!("Позначка {} — {}", &r.id[..8], b.kind.label_uk());
            println!("  видимість: {}", b.visibility.label_uk());
            if b.visibility != Visibility::Private {
                println!(
                    "  місце загрублено до ±{} м, поширення не раніше ніж за {} хв",
                    b.precision_m,
                    (store.outbox.get(&r.id).copied().unwrap_or(now) - now).max(0) / 60
                );
            }
            if let Some(n) = notice {
                println!("  ⚠ {n}");
            }
            println!(
                "  діє до: {} год від створення",
                (b.expires_at - b.created_at) / 3600
            );
            println!("  порада: {}", b.kind.advice_uk());
        }
        CommunityCmd::Vote {
            id: rid,
            confirm,
            refute,
            visibility,
        } => {
            if confirm == refute {
                return Err(Error::invalid("вкажіть --confirm або --refute"));
            }
            let (id, mut store) = open(dir)?;
            let verdict = if confirm {
                Verdict::Confirm
            } else {
                Verdict::Refute
            };
            let (v, notice) = store.vote(&rid, verdict, &id, vis(visibility.as_deref())?, now)?;
            store.save(dir)?;
            println!(
                "Голос {} записано ({}); видимість: {}",
                &v.id[..8],
                if confirm {
                    "підтверджую"
                } else {
                    "спростовую"
                },
                v.body.visibility.label_uk()
            );
            if let Some(n) = notice {
                println!("  ⚠ {n}");
            }
        }
        CommunityCmd::Comment {
            id: rid,
            text,
            visibility,
        } => {
            let (id, mut store) = open(dir)?;
            let (c, notice) = store.comment(&rid, &text, &id, vis(visibility.as_deref())?, now)?;
            store.save(dir)?;
            println!(
                "Коментар до позначки {} записано; видимість: {}",
                &c.body.report_id[..8],
                c.body.visibility.label_uk()
            );
            if let Some(n) = notice {
                println!("  ⚠ {n}");
            }
        }
        CommunityCmd::Thread { id: rid } => {
            let (id, store) = open(dir)?;
            let me = id.author();
            let r = store.find_report(&rid)?;
            let s = store
                .scored(&me, now)
                .into_iter()
                .find(|s| s.report.id == r.id)
                .ok_or_else(|| Error::NotFound(format!("чинна позначка {rid}")))?;
            let b = &r.body;
            let who = |a: &str| {
                if a == me {
                    "я".to_string()
                } else {
                    store
                        .trust
                        .contacts
                        .get(a)
                        .cloned()
                        .unwrap_or_else(|| fingerprint(a))
                }
            };
            println!(
                "{} — {} ({}), {}, впевненість {:.0}%, підтвердили {}, спростували {}",
                &r.id[..8],
                b.kind.label_uk(),
                who(&b.author),
                ago(now, b.created_at),
                s.confidence * 100.0,
                s.confirms,
                s.refutes
            );
            for m in &b.measures {
                println!("  {}", m.describe_uk());
            }
            if let Some(n) = &b.note {
                println!("  примітка: {n}");
            }
            let comments = store.items.comments_for(&r.id);
            println!("Обговорення: {}", comments.len());
            for c in comments {
                println!(
                    "  [{}, {}] {}",
                    who(&c.body.author),
                    ago(now, c.body.at),
                    c.body.text
                );
            }
            println!("Порада: {}", b.kind.advice_uk());
        }
        CommunityCmd::List { near, radius_km } => {
            let (id, store) = open(dir)?;
            let center = near.as_deref().map(LatLon::parse).transpose()?;
            let me = id.author();
            let all = store.scored(&me, now);
            let shown: Vec<_> = all
                .iter()
                .filter(|s| {
                    center.is_none_or(|c| {
                        c.haversine_m(&s.report.body.location()) <= radius_km * 1000.0
                    })
                })
                .collect();
            println!("Чинних позначок: {} (показано {})", all.len(), shown.len());
            for s in shown {
                let b = &s.report.body;
                let ms: Vec<String> = b.measures.iter().map(|m| m.describe_uk()).collect();
                let talk = store.items.comments_for(&s.report.id).len();
                println!(
                    "  {} {:<28} {:.5},{:.5} ±{} м  {}  впевненість {:.0}% (+{} −{}){}{}{}",
                    &s.report.id[..8],
                    b.kind.label_uk(),
                    b.location().lat,
                    b.location().lon,
                    b.precision_m,
                    ago(now, b.created_at),
                    s.confidence * 100.0,
                    s.confirms,
                    s.refutes,
                    if ms.is_empty() {
                        String::new()
                    } else {
                        format!("  {}", ms.join(", "))
                    },
                    if talk > 0 {
                        format!("  коментарів {talk}")
                    } else {
                        String::new()
                    },
                    if s.mine {
                        "  [моя]".to_string()
                    } else {
                        format!("  [{}]", fingerprint(&b.author))
                    }
                );
            }
            println!("{COMMUNITY_DISCLAIMER}");
        }
        CommunityCmd::Alerts {
            route,
            shipment,
            height,
            width,
            mass,
            corridor_m,
        } => {
            let (id, store) = open(dir)?;
            let poly = read_line_geojson(&route)?;
            let conv = shipment
                .map(|p| Shipment::load(&p))
                .transpose()?
                .map(|s| s.convoy);
            let o = AlertOptions {
                corridor_m,
                convoy_height_m: height.or(conv.as_ref().map(|c| c.height_m)),
                convoy_width_m: width.or(conv.as_ref().map(|c| c.width_m)),
                convoy_mass_t: mass.or(conv.as_ref().map(|c| c.gross_mass_t)),
                ..AlertOptions::default()
            };
            let alerts = alerts_along(&store, &poly, &o, &id.author(), now);
            if alerts.is_empty() {
                println!("Уздовж маршруту позначок водіїв немає.");
            }
            for a in &alerts {
                println!(
                    "  {}км {:>6.1}  {}",
                    if a.stop { "⛔ " } else { "⚠ " },
                    a.km,
                    a.text
                );
            }
            println!("{COMMUNITY_DISCLAIMER}");
        }
        CommunityCmd::Radio { cmd } => run_radio(cmd, dir, now)?,
        CommunityCmd::Trust {
            add,
            name,
            block,
            unblock,
        } => {
            let (id, mut store) = open(dir)?;
            let check = |k: &str| -> Result<String> {
                let k = k.trim().to_lowercase();
                if k.len() != 64 || !k.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(Error::invalid(
                        "потрібен повний відкритий ключ (64 символи з `whoami`)",
                    ));
                }
                if k == id.author() {
                    return Err(Error::invalid("це ваш власний ключ"));
                }
                Ok(k)
            };
            if let Some(k) = add {
                let k = check(&k)?;
                store.trust.blocked.remove(&k);
                store
                    .trust
                    .contacts
                    .insert(k, name.unwrap_or_else(|| "довірений".into()));
            }
            if let Some(k) = block {
                let k = check(&k)?;
                store.trust.contacts.remove(&k);
                store.items.reports.retain(|_, r| r.body.author != k);
                store.items.votes.retain(|_, v| v.body.author != k);
                store.items.radio.remove(&k);
                store.trust.blocked.insert(k);
            }
            if let Some(k) = unblock {
                store.trust.blocked.remove(&check(&k)?);
            }
            store.save(dir)?;
            println!("Довірені:");
            for (k, n) in &store.trust.contacts {
                println!("  {} {n}", fingerprint(k));
            }
            println!("Заблокованих: {}", store.trust.blocked.len());
        }
        CommunityCmd::Group { cmd } => run_group(cmd, dir, now)?,
        CommunityCmd::Export {
            out,
            channel,
            no_forward,
            no_encrypt,
        } => {
            let (id, store) = open(dir)?;
            let ch = Visibility::parse(&channel)?;
            if ch == Visibility::Private {
                return Err(Error::invalid("приватні записи не експортуються"));
            }
            let r = ring(dir)?;
            let use_ring = (!no_encrypt).then_some(&r);
            let (b, sealed) = outgoing(&store, &id.author(), ch, !no_forward, use_ring, now)?;
            b.write(&out)?;
            println!(
                "Пакет {}: позначок {}, голосів {}, коментарів {}, рацій {} відкрито, запечатано ключем групи {} (канал: {})",
                out.display(),
                b.reports.len(),
                b.votes.len(),
                b.comments.len(),
                b.radio.len(),
                sealed,
                ch.label_uk()
            );
            warn_plain_group(&b, ch, &r);
            let waiting = store.outbox.values().filter(|t| **t > now).count();
            if waiting > 0 {
                println!("Ще {waiting} моїх записів чекають на затримку приватності й підуть наступного разу.");
            }
        }
        CommunityCmd::Import { file, channel } => {
            let (_, mut store) = open(dir)?;
            let b = Bundle::read(&file)?;
            let r = ring(dir)?;
            let (st, os) = incoming(&mut store, b, Visibility::parse(&channel)?, Some(&r), now);
            store.save(dir)?;
            println!(
                "Прийнято {}, уже були {}, відхилено {}",
                st.added,
                st.duplicate,
                st.rejected.len()
            );
            print_open_stats(&os);
            for r in st.rejected.iter().take(10) {
                println!("  ✗ {r}");
            }
        }
        CommunityCmd::Sync {
            url,
            token: t,
            channel,
            no_forward,
        } => {
            let (id, mut store) = open(dir)?;
            let target = SyncTarget {
                url,
                token: token(t),
                audience: Visibility::parse(&channel)?,
            };
            let r = ring(dir)?;
            let s = sync_http(
                &mut store,
                &id.author(),
                &target,
                !no_forward,
                Some(&r),
                now,
            )?;
            store.save(dir)?;
            println!(
                "Відправлено {} (з них запечатано ключем групи {}; сервер прийняв {}), отримано нових {}, відхилено {}",
                s.sent,
                s.sealed_sent,
                s.accepted_by_server,
                s.received,
                s.rejected_locally.len()
            );
            print_open_stats(&s.opened);
            if target.audience == Visibility::Group && r.active().is_none() {
                println!("Увага: ключа групи немає, тож власник сервера бачить записи групи. `oversize community group new` або `group join`.");
            }
        }
        CommunityCmd::Serve {
            listen,
            state,
            channel,
            token: t,
            sealed_only,
        } => {
            let accept = Visibility::parse(&channel)?;
            let mut tok = token(t);
            if accept == Visibility::Group && tok.is_none() {
                let mut b = [0u8; 12];
                ot_community::identity::fill_random(&mut b)?;
                let t = ot_community::identity::to_hex(&b);
                println!("Пароль групи на цей запуск: {t}");
                println!("  (передайте його водіям колони усно чи в особистому повідомленні; не в загальний чат)");
                tok = Some(t);
            }
            let cfg = ServeConfig {
                listen: listen.clone(),
                state_file: state.unwrap_or_else(|| dir.join("relay.json")),
                accept,
                token: tok,
                sealed_only,
            };
            println!(
                "Сервер ({}) слухає {listen}; стан — {}. IP-адреси не записуються. Ctrl+C — зупинити.",
                cfg.accept.label_uk(),
                cfg.state_file.display()
            );
            let port = listen.rsplit(':').next().unwrap_or("8787");
            if listen.starts_with("0.0.0.0") {
                if let Some(ip) = lan_ip() {
                    println!("Водії колони синхронізуються так:");
                    println!("  oversize community sync --url http://{ip}:{port} --token <пароль>");
                }
            } else if listen.starts_with("127.") || listen.starts_with("localhost") {
                println!("Сервер доступний лише на цьому комп'ютері. Для колони: --listen 0.0.0.0:{port}");
            }
            serve(&cfg)?;
        }
    }
    Ok(())
}

fn print_open_stats(os: &ot_community::group::OpenStats) {
    if os.opened > 0 {
        println!("Розшифровано записів групи: {}", os.opened);
    }
    if os.unknown_key > 0 {
        println!(
            "Не прочитано {} записів іншої групи чи ключа, якого тут немає (попросіть новий код у своїй групі).",
            os.unknown_key
        );
    }
    if !os.failed.is_empty() {
        println!(
            "Відкинуто пошкоджених чи підроблених конвертів: {}",
            os.failed.len()
        );
    }
}

fn warn_plain_group(b: &Bundle, ch: Visibility, r: &KeyRing) {
    let open_group = b
        .reports
        .iter()
        .filter(|x| x.body.visibility == Visibility::Group)
        .count()
        + b.votes
            .iter()
            .filter(|x| x.body.visibility == Visibility::Group)
            .count()
        + b.comments
            .iter()
            .filter(|x| x.body.visibility == Visibility::Group)
            .count()
        + b.radio
            .iter()
            .filter(|x| x.body.visibility == Visibility::Group)
            .count();
    if ch == Visibility::Group && open_group > 0 {
        if r.active().is_none() {
            println!("Увага: {open_group} записів групи у файлі не зашифровані (ключа групи немає). `oversize community group new` або `group join`.");
        } else {
            println!("Увага: {open_group} записів групи у файлі не зашифровані (--no-encrypt).");
        }
    }
}

/// Адреса цього комп'ютера в локальній мережі (точка доступу колони). Пакети не надсилаються:
/// UDP-«з'єднання» лише обирає мережевий інтерфейс.
fn lan_ip() -> Option<std::net::IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.168.255.255:9").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

fn run_radio(cmd: RadioCmd, dir: &Path, now: i64) -> Result<()> {
    let (id, mut store) = open(dir)?;
    let me = id.author();
    match cmd {
        RadioCmd::Set {
            callsign,
            freq,
            cb,
            pmr,
            mode,
            ctcss,
            channel,
            region,
            note,
            visibility,
            days,
        } => {
            let f = match (freq, cb, pmr) {
                (Some(f), _, _) => radio::parse_mhz(&f)?,
                (_, Some(c), _) => {
                    radio::cb_channel_freq_hz(c).ok_or_else(|| Error::invalid("канал CB: 1–40"))?
                }
                (_, _, Some(c)) => radio::pmr446_channel_freq_hz(c)
                    .ok_or_else(|| Error::invalid("канал PMR446: 1–16"))?,
                _ => return Err(Error::invalid("вкажіть --freq, --cb або --pmr")),
            };
            let mode = match mode {
                Some(m) => RadioMode::parse(&m)?,
                None if radio::cb_channel_of(f).is_some() => RadioMode::Am,
                None => RadioMode::Fm,
            };
            let requested = Visibility::parse(&visibility)?;
            let (v, notice) = store.policy.effective_visibility(requested, None);
            let p = compose_profile(
                &id,
                &callsign,
                f,
                mode,
                ctcss.map(|c| (c * 10.0).round() as u16),
                channel,
                region,
                note,
                v,
                now,
                days * 86_400,
            )?;
            println!("Профіль рації: {}", p.body.summary_uk());
            println!("  видимість: {}", v.label_uk());
            if let Some(n) = notice {
                println!("  ⚠ {n}");
            }
            if let Some(n) = p.body.band_notice_uk() {
                println!("  ⚠ {n}");
            }
            store.set_own_radio(p, now);
            store.save(dir)?;
        }
        RadioCmd::Show => match store.items.radio.get(&me) {
            Some(p) => println!(
                "{} (видимість: {}, діє ще {} год)",
                p.body.summary_uk(),
                p.body.visibility.label_uk(),
                (p.body.expires_at - now) / 3600
            ),
            None => {
                println!("Профілю рації немає. `oversize community radio set --callsign … --cb 15`")
            }
        },
        RadioCmd::List => {
            let others: Vec<_> = store
                .items
                .radio
                .values()
                .filter(|p| p.body.author != me)
                .collect();
            println!("Рації водіїв: {}", others.len());
            for p in others {
                let who = store
                    .trust
                    .contacts
                    .get(&p.body.author)
                    .cloned()
                    .unwrap_or_else(|| fingerprint(&p.body.author));
                println!(
                    "  {}  [{who}, {}]",
                    p.body.summary_uk(),
                    ago(now, p.body.updated_at)
                );
            }
        }
        RadioCmd::Clear => {
            store.items.radio.remove(&me);
            store.outbox.remove(&me);
            store.save(dir)?;
            println!("Профіль рації прибрано з цього пристрою. Уже поширені копії зникнуть, коли мине їхній термін дії.");
        }
    }
    Ok(())
}

/// Сітки й гілки над дорогою з позначок водіїв — для маршруту (`route --community`).
/// Повертає позначки й допуск прив'язки до дороги (точність місця, не менше 15 м).
/// Виміряна висота береться лише з точних позначок (±30 м), своїх або з упевненістю від 80%;
/// решта лише позначає ділянку «заміряти лідаром», бо чужа позначка не може сама дозволити проїзд.
pub fn overhead_marks(dir: &Path) -> Result<Vec<(ot_maps::Feature, f64)>> {
    if !dir.join(KEY_FILE).exists() {
        return Ok(Vec::new());
    }
    let (id, store) = open(dir)?;
    let now = now_unix();
    let min = AlertOptions::default().min_confidence;
    let mut out = Vec::new();
    for s in store.scored(&id.author(), now) {
        let b = &s.report.body;
        let kind = match b.kind {
            ReportKind::OverheadNet => "антидронова сітка",
            ReportKind::OverhangingTrees => "крони",
            _ => continue,
        };
        if s.confidence < min {
            continue;
        }
        let mut props = serde_json::Map::new();
        props.insert("kind".into(), serde_json::json!(kind));
        props.insert(
            "date".into(),
            serde_json::json!(format!("позначка водіїв, {}", ago(now, b.created_at))),
        );
        let exact = b.precision_m <= 30 && (s.mine || s.confidence >= 0.8);
        if let (true, Some(Measure::HeightCm(h))) = (exact, b.measure("height_cm")) {
            props.insert("height_m".into(), serde_json::json!(*h as f64 / 100.0));
        }
        out.push((
            ot_maps::Feature {
                id: Some(s.report.id.clone()),
                geometry: ot_maps::Geometry::Point(b.location()),
                properties: props,
            },
            (b.precision_m as f64).max(15.0),
        ));
    }
    Ok(out)
}
