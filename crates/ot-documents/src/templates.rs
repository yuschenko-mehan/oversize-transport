//! Шаблони документів, які заповнюються з даних перевезення.

use crate::model::{Block, Document};
use ot_core::{Lang, Shipment};
use ot_routing::RoutePlan;
use ot_rules::{Assessment, Jurisdiction};

pub struct DocContext<'a> {
    pub shipment: &'a Shipment,
    pub jurisdiction: &'a Jurisdiction,
    pub assessment: &'a Assessment,
    pub route: Option<&'a RoutePlan>,
    /// Дата складання (РРРР-ММ-ДД).
    pub today: &'a str,
}

const DRAFT_UK: &str = "ЧЕРНЕТКА. Не є офіційним бланком. Перевірте актуальну форму й вимоги органу перед поданням. Підписує й подає заявник.";
const DRAFT_EN: &str = "DRAFT. Not an official form. Check the authority's current form and requirements before submitting. The applicant signs and submits.";

fn f2(v: f64) -> String {
    format!("{v:.2}")
}

fn dims_table(ctx: &DocContext, lang: Lang) -> Block {
    let c = &ctx.shipment.convoy;
    let l = &ctx.jurisdiction.limits;
    let (h, rows_names) = match lang {
        Lang::Uk => (
            vec![
                "Параметр".to_string(),
                "Фактично".into(),
                "Допустимо без дозволу".into(),
            ],
            [
                "Довжина автопоїзда, м",
                "Ширина, м",
                "Висота від поверхні дороги, м",
                "Фактична маса, т",
                "Найбільше навантаження на вісь, т",
                "Звис вантажу ззаду, м",
            ],
        ),
        _ => (
            vec![
                "Parameter".to_string(),
                "Actual".into(),
                "Legal limit".into(),
            ],
            [
                "Overall length, m",
                "Width, m",
                "Height above road, m",
                "Gross mass, t",
                "Max axle load, t",
                "Rear overhang, m",
            ],
        ),
    };
    let vals = [
        (c.length_m, l.length_m),
        (c.width_m, l.width_m),
        (c.height_m, l.height_m),
        (c.gross_mass_t, l.gross_mass_t),
        (c.max_axle_load_t(), l.single_axle_t),
        (c.rear_overhang_m, l.rear_overhang_m),
    ];
    let rows = rows_names
        .iter()
        .zip(vals)
        .map(|(n, (a, b))| {
            vec![
                n.to_string(),
                format!("{}{}", f2(a), if a > b + 1e-9 { " ⚠" } else { "" }),
                f2(b),
            ]
        })
        .collect();
    Block::Table { header: h, rows }
}

fn axle_table(ctx: &DocContext, lang: Lang) -> Block {
    let header = match lang {
        Lang::Uk => vec![
            "№ осі".to_string(),
            "Відстань від попередньої, м".into(),
            "Навантаження, т".into(),
            "Коліс".into(),
        ],
        _ => vec![
            "Axle".to_string(),
            "Spacing from previous, m".into(),
            "Load, t".into(),
            "Wheels".into(),
        ],
    };
    let rows = ctx
        .shipment
        .convoy
        .axles
        .iter()
        .enumerate()
        .map(|(i, a)| {
            vec![
                (i + 1).to_string(),
                f2(a.spacing_m),
                f2(a.load_t),
                a.wheels.to_string(),
            ]
        })
        .collect();
    Block::Table { header, rows }
}

fn route_table(r: &RoutePlan, lang: Lang) -> Block {
    let header = match lang {
        Lang::Uk => vec![
            "№".to_string(),
            "Дорога / вулиця".into(),
            "Область".into(),
            "Довжина, км".into(),
            "Від (шир., довг.)".into(),
            "До (шир., довг.)".into(),
        ],
        _ => vec![
            "#".to_string(),
            "Road".into(),
            "Region".into(),
            "Length, km".into(),
            "From (lat, lon)".into(),
            "To (lat, lon)".into(),
        ],
    };
    let rows = r
        .legs
        .iter()
        .enumerate()
        .map(|(i, l)| {
            vec![
                (i + 1).to_string(),
                l.road.clone(),
                l.region.clone().unwrap_or_else(|| "—".into()),
                format!("{:.1}", l.length_m / 1000.0),
                format!("{:.5}, {:.5}", l.from.lat, l.from.lon),
                format!("{:.5}, {:.5}", l.to.lat, l.to.lon),
            ]
        })
        .collect();
    Block::Table { header, rows }
}

fn carrier_block(ctx: &DocContext) -> Vec<String> {
    let p = &ctx.shipment.carrier;
    vec![
        format!("Перевізник (заявник): {}", p.name),
        format!(
            "Код ЄДРПОУ / РНОКПП: {}",
            if p.code.is_empty() {
                "________"
            } else {
                &p.code
            }
        ),
        format!(
            "Адреса: {}",
            if p.address.is_empty() {
                "________"
            } else {
                &p.address
            }
        ),
        format!("Телефон, e-mail: {} {}", p.phone, p.email),
    ]
}

fn cargo_lines(ctx: &DocContext) -> Vec<String> {
    let s = ctx.shipment;
    let c = &s.cargo;
    vec![
        format!(
            "Характер і категорія вантажу: {} — {}{}",
            c.kind.label_uk(),
            c.description,
            if c.description.contains("подільн") {
                ""
            } else if c.divisible {
                " (подільний)"
            } else {
                " (неподільний)"
            }
        ),
        format!(
            "Габарити вантажу (Д×Ш×В): {:.2} × {:.2} × {:.2} м, маса {:.1} т",
            c.length_m, c.width_m, c.height_m, c.mass_t
        ),
        format!(
            "Транспортний засіб: {} {}{}",
            s.convoy.tractor,
            s.convoy.tractor_plate,
            s.convoy
                .trailer
                .as_ref()
                .map(|t| format!(
                    ", напівпричіп/причіп {t} {}",
                    s.convoy.trailer_plate.clone().unwrap_or_default()
                ))
                .unwrap_or_default()
        ),
        format!("Строк перевезення: з {} по {}", s.date_from, s.date_to),
        format!("Кількість рейсів: {}", s.trips),
        format!(
            "Небезпечний вантаж: {}",
            c.dangerous_goods.clone().unwrap_or_else(|| "немає".into())
        ),
    ]
}

fn route_summary(ctx: &DocContext) -> Vec<Block> {
    match ctx.route {
        Some(r) => {
            let mut v = vec![
                Block::Para(format!(
                    "Маршрут: від {:.5}, {:.5} до {:.5}, {:.5}; довжина {:.1} км; області: {}.",
                    r.from.lat,
                    r.from.lon,
                    r.to.lat,
                    r.to.lon,
                    r.length_m / 1000.0,
                    if r.regions.is_empty() {
                        "не визначено".into()
                    } else {
                        r.regions.join(", ")
                    }
                )),
                route_table(r, Lang::Uk),
            ];
            if !r.structures.is_empty() {
                v.push(Block::Para("Штучні споруди й перетини на маршруті:".into()));
                v.push(Block::Bullets(
                    r.structures
                        .iter()
                        .map(|s| {
                            format!(
                                "{} — {} ({:.5}, {:.5}): {}",
                                s.kind, s.road, s.location.lat, s.location.lon, s.detail
                            )
                        })
                        .collect(),
                ));
            }
            for a in &r.access {
                v.push(Block::Para(format!(
                    "Під'їзд поза дорогою ({}): {:.0} м — умовно, лише після огляду на місці, згоди власника земельних ділянок і обстеження на вибухонебезпечні предмети:",
                    a.label, a.length_m
                )));
                v.push(Block::Bullets(
                    a.by_terrain
                        .iter()
                        .map(|(k, m)| format!("{k}: {m:.0} м"))
                        .chain(a.conditions.iter().map(|c| format!("умова: {c}")))
                        .collect(),
                ));
            }
            v
        }
        None => vec![Block::Para(
            "Маршрут: ________ (додайте схему маршруту)".into(),
        )],
    }
}

/// Заява на погодження маршруту (Україна).
pub fn ua_route_approval_request(ctx: &DocContext) -> Document {
    let multi = ctx.route.is_some_and(|r| r.regions.len() > 1);
    let addressee = if multi {
        "Державному агентству відновлення та розвитку інфраструктури України".to_string()
    } else {
        let region = ctx
            .route
            .and_then(|r| r.regions.first().cloned())
            .unwrap_or_else(|| "________".into());
        format!("Службі відновлення та розвитку інфраструктури у {region} області")
    };
    let a = ctx.assessment;
    let mut b = vec![
        Block::Warning(DRAFT_UK.into()),
        Block::Para(addressee),
        Block::Heading(1, "ЗАЯВА на погодження маршруту руху великогабаритного та/або великовагового транспортного засобу".into()),
        Block::Para(format!("Дата: {}", ctx.today)),
        Block::Bullets(carrier_block(ctx)),
        Block::Para("Прошу погодити маршрут руху транспортного засобу з такими параметрами:".into()),
        Block::Bullets(cargo_lines(ctx)),
        dims_table(ctx, Lang::Uk),
        Block::Para("Навантаження на осі:".into()),
        axle_table(ctx, Lang::Uk),
    ];
    b.extend(route_summary(ctx));
    b.push(Block::Para(format!(
        "Висновок за даними заявника: {}{}.",
        if a.oversize {
            "великогабаритний"
        } else {
            ""
        },
        if a.overweight {
            if a.oversize {
                " і великоваговий"
            } else {
                "великоваговий"
            }
        } else {
            ""
        }
    )));
    b.push(Block::Para("Оплату за проїзд зобов'язуюсь здійснити після отримання розрахунку. Про перенесення чи скасування рейсу повідомлю не пізніше ніж за добу.".into()));
    b.push(Block::Para("Додатки: відомість вантажу й транспортного засобу; схема маршруту; копії реєстраційних документів ТЗ.".into()));
    b.push(Block::Signature(
        "підпис заявника або КЕП — ставить заявник".into(),
    ));
    Document {
        id: "zayava_pogodzhennya_marshrutu".into(),
        title: "Заява на погодження маршруту".into(),
        lang: Lang::Uk,
        blocks: b,
    }
}

/// Заява на дозвіл на рух до Національної поліції (Україна).
pub fn ua_police_permit_request(ctx: &DocContext) -> Document {
    let mut b = vec![
        Block::Warning(DRAFT_UK.into()),
        Block::Para("До уповноваженого підрозділу Національної поліції України (через ЦНАП)".into()),
        Block::Heading(1, "ЗАЯВА на отримання дозволу на рух великогабаритного та/або великовагового транспортного засобу".into()),
        Block::Para(format!("Дата: {}", ctx.today)),
        Block::Bullets(carrier_block(ctx)),
        Block::Bullets(cargo_lines(ctx)),
        dims_table(ctx, Lang::Uk),
    ];
    b.extend(route_summary(ctx));
    let escorts: Vec<String> = ctx
        .assessment
        .requirements
        .iter()
        .filter(|r| {
            matches!(
                r.rule.kind,
                ot_rules::RequirementKind::CoverVehicle | ot_rules::RequirementKind::PoliceEscort
            )
        })
        .map(|r| format!("{} ({})", r.rule.title, r.because))
        .collect();
    if !escorts.is_empty() {
        b.push(Block::Para(
            "Потреба в супроводі за даними заявника:".into(),
        ));
        b.push(Block::Bullets(escorts));
    }
    b.push(Block::Para(format!(
        "Найбільша швидкість руху: {:.0} км/год.",
        ctx.shipment.convoy.max_speed_kmh
    )));
    b.push(Block::Para("Додатки: погодження маршруту власниками доріг (номери й дати — ________), відомість вантажу, схема маршруту.".into()));
    b.push(Block::Signature(
        "підпис заявника або КЕП — ставить заявник".into(),
    ));
    Document {
        id: "zayava_dozvil_na_rukh".into(),
        title: "Заява на дозвіл на рух".into(),
        lang: Lang::Uk,
        blocks: b,
    }
}

/// Відомість вантажу й транспортного засобу.
pub fn cargo_sheet(ctx: &DocContext) -> Document {
    let lang = if ctx.jurisdiction.language == Lang::Uk {
        Lang::Uk
    } else {
        Lang::En
    };
    let s = ctx.shipment;
    let mut b = vec![Block::Warning(
        if lang == Lang::Uk { DRAFT_UK } else { DRAFT_EN }.into(),
    )];
    if lang == Lang::Uk {
        b.push(Block::Heading(
            1,
            "Відомість вантажу та транспортного засобу".into(),
        ));
        b.push(Block::Bullets(cargo_lines(ctx)));
    } else {
        b.push(Block::Heading(1, "Cargo and vehicle data sheet".into()));
        b.push(Block::Bullets(vec![
            format!(
                "Cargo: {} ({})",
                s.cargo.description,
                s.cargo.kind.label_uk()
            ),
            format!(
                "Cargo dimensions L×W×H: {:.2} × {:.2} × {:.2} m, mass {:.1} t",
                s.cargo.length_m, s.cargo.width_m, s.cargo.height_m, s.cargo.mass_t
            ),
            format!(
                "Vehicle: {} {} {}",
                s.convoy.tractor,
                s.convoy.tractor_plate,
                s.convoy.trailer.clone().unwrap_or_default()
            ),
            format!(
                "Period: {} – {}, trips: {}",
                s.date_from, s.date_to, s.trips
            ),
        ]));
    }
    b.push(dims_table(ctx, lang));
    b.push(axle_table(ctx, lang));
    let groups: Vec<String> = s
        .convoy
        .axle_groups(ctx.jurisdiction.limits.group_spacing_m)
        .iter()
        .enumerate()
        .map(|(i, g)| {
            format!(
                "{} {}: {} {}, {:.1} t",
                if lang == Lang::Uk {
                    "Група"
                } else {
                    "Group"
                },
                i + 1,
                g.axles,
                if lang == Lang::Uk { "ос." } else { "axle(s)" },
                g.total_load_t
            )
        })
        .collect();
    b.push(Block::Bullets(groups));
    if !ctx.assessment.data_issues.is_empty() {
        b.push(Block::Warning(format!(
            "Перевірте дані: {}",
            ctx.assessment.data_issues.join("; ")
        )));
    }
    Document {
        id: "vidomist_vantazhu".into(),
        title: "Відомість вантажу та ТЗ".into(),
        lang,
        blocks: b,
    }
}

/// Схема маршруту (таблиця; малюнок — окремий SVG).
pub fn route_scheme(ctx: &DocContext) -> Option<Document> {
    let r = ctx.route?;
    let mut b = vec![
        Block::Warning(DRAFT_UK.into()),
        Block::Heading(1, "Схема маршруту руху".into()),
    ];
    b.extend(route_summary(ctx));
    b.push(Block::Para(format!(
        "Орієнтовний час руху: {:.1} год за найбільшої швидкості {:.0} км/год.",
        r.est_hours, ctx.shipment.convoy.max_speed_kmh
    )));
    if let Some(g) = r.max_grade_pct {
        b.push(Block::Para(format!(
            "Найбільший поздовжній ухил за моделлю рельєфу: {g:.1}%."
        )));
    }
    if !r.excluded.is_empty() {
        b.push(Block::Para("Ділянки, яких маршрут уникає:".into()));
        b.push(Block::Bullets(
            r.excluded
                .iter()
                .map(|(k, v)| format!("{k}: {v} ділянок графа"))
                .collect(),
        ));
    }
    if !r.warnings.is_empty() {
        b.push(Block::Heading(2, "Попередження".into()));
        b.push(Block::Bullets(r.warnings.clone()));
    }
    b.push(Block::Para(
        "Малюнок схеми: файл skhema_marshrutu.svg.".into(),
    ));
    if !r.attribution.is_empty() {
        b.push(Block::Heading(2, "Джерела карти".into()));
        b.push(Block::Bullets(r.attribution.clone()));
    }
    Some(Document {
        id: "skhema_marshrutu".into(),
        title: "Схема маршруту".into(),
        lang: Lang::Uk,
        blocks: b,
    })
}

/// Загальна англомовна заявка для країн без власного шаблону.
pub fn generic_application(ctx: &DocContext) -> Document {
    let s = ctx.shipment;
    let mut b = vec![
        Block::Warning(DRAFT_EN.into()),
        Block::Heading(
            1,
            format!(
                "Application for an abnormal/oversize load movement permit — {}",
                ctx.jurisdiction.name
            ),
        ),
        Block::Para(format!("Date: {}", ctx.today)),
        Block::Bullets(vec![
            format!("Applicant (carrier): {}", s.carrier.name),
            format!(
                "Registration / tax code: {}",
                if s.carrier.code.is_empty() {
                    "________"
                } else {
                    &s.carrier.code
                }
            ),
            format!("Address: {}", s.carrier.address),
            format!("Contact: {} {}", s.carrier.phone, s.carrier.email),
            format!(
                "Cargo: {}, indivisible: {}",
                s.cargo.description,
                if s.cargo.divisible { "no" } else { "yes" }
            ),
            format!(
                "Period: {} – {}, trips: {}",
                s.date_from, s.date_to, s.trips
            ),
        ]),
        dims_table(ctx, Lang::En),
        axle_table(ctx, Lang::En),
    ];
    if let Some(r) = ctx.route {
        b.push(Block::Para(format!(
            "Route length: {:.1} km",
            r.length_m / 1000.0
        )));
        b.push(route_table(r, Lang::En));
    }
    b.push(Block::Signature(
        "applicant's signature — to be signed by the applicant".into(),
    ));
    Document {
        id: format!("application_{}", ctx.jurisdiction.code.to_ascii_lowercase()),
        title: "Permit application".into(),
        lang: Lang::En,
        blocks: b,
    }
}

/// Висновок про перевезення: що перевищено, що потрібно, джерела.
pub fn assessment_summary(ctx: &DocContext) -> Document {
    let a = ctx.assessment;
    let j = ctx.jurisdiction;
    let mut b = vec![
        Block::Warning(DRAFT_UK.into()),
        Block::Heading(
            1,
            format!("Висновок щодо перевезення {} ({})", ctx.shipment.id, j.name),
        ),
    ];
    b.push(Block::Para(format!("Статус правил: {}", j.status)));
    if a.exceedances.is_empty() {
        b.push(Block::Para(
            "Перевищень допустимих габаритів і мас не виявлено.".into(),
        ));
    } else {
        b.push(Block::Bullets(
            a.exceedances
                .iter()
                .map(|e| format!("{}: {:.2} (допустимо {:.2})", e.parameter, e.value, e.limit))
                .collect(),
        ));
    }
    b.push(Block::Heading(
        2,
        "Потрібні дозволи, погодження й заходи".into(),
    ));
    b.push(Block::Bullets(
        a.requirements
            .iter()
            .map(|r| {
                format!(
                    "{}{} — {}; підстава: {}",
                    r.rule.title,
                    if r.rule.mandatory {
                        ""
                    } else {
                        " (рекомендовано)"
                    },
                    r.rule.authority,
                    r.because
                )
            })
            .collect(),
    ));
    b.push(Block::Heading(2, "Мінна безпека".into()));
    b.push(Block::Para(ot_hazards::MINE_DISCLAIMER.into()));
    b.push(Block::Heading(2, "Джерела".into()));
    b.push(Block::Bullets(
        j.sources
            .iter()
            .map(|s| format!("{} — {} (перевірено {})", s.title, s.url, s.checked))
            .collect(),
    ));
    if !j.notes.is_empty() {
        b.push(Block::Bullets(j.notes.clone()));
    }
    Document {
        id: "vysnovok".into(),
        title: "Висновок".into(),
        lang: Lang::Uk,
        blocks: b,
    }
}

/// Усі документи, яких вимагають спрацьовані правила, плюс висновок і схема.
pub fn build_all(ctx: &DocContext) -> Vec<Document> {
    let mut wanted: Vec<String> = Vec::new();
    for r in &ctx.assessment.requirements {
        for d in &r.rule.documents {
            if !wanted.contains(d) {
                wanted.push(d.clone());
            }
        }
    }
    let mut out = vec![assessment_summary(ctx)];
    for w in wanted {
        match w.as_str() {
            "ua_route_approval_request" => out.push(ua_route_approval_request(ctx)),
            "ua_police_permit_request" => out.push(ua_police_permit_request(ctx)),
            "cargo_sheet" => out.push(cargo_sheet(ctx)),
            "route_scheme" => out.extend(route_scheme(ctx)),
            "generic_application" => out.push(generic_application(ctx)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docx::to_docx;
    use ot_core::{Axle, Cargo, CargoKind, Convoy, Party};
    use ot_rules::{assess, Facts};

    fn shipment() -> Shipment {
        Shipment {
            id: "T-1".into(),
            cargo: Cargo {
                kind: CargoKind::Bulldozer,
                description: "бульдозер 25 т".into(),
                length_m: 7.0,
                width_m: 3.9,
                height_m: 3.4,
                mass_t: 25.0,
                divisible: false,
                self_propelled: false,
                dangerous_goods: None,
            },
            convoy: Convoy {
                tractor: "тягач".into(),
                tractor_plate: "AA0000AA".into(),
                trailer: Some("трал".into()),
                trailer_plate: Some("AA0000XF".into()),
                length_m: 19.0,
                width_m: 3.9,
                height_m: 4.3,
                gross_mass_t: 45.0,
                axles: (0..6)
                    .map(|i| Axle {
                        spacing_m: if i == 0 { 0.0 } else { 1.4 },
                        load_t: 7.5,
                        wheels: 4,
                        driving: i < 3,
                    })
                    .collect(),
                front_overhang_m: 0.0,
                rear_overhang_m: 0.0,
                min_turn_radius_m: 12.0,
                max_speed_kmh: 40.0,
            },
            carrier: Party {
                name: "ТОВ «Демо»".into(),
                ..Default::default()
            },
            consignor: None,
            date_from: "2027-01-10".into(),
            date_to: "2027-01-12".into(),
            trips: 1,
            jurisdiction: "UA".into(),
        }
    }

    #[test]
    fn builds_ua_docs() {
        let j = Jurisdiction::builtin("UA").unwrap();
        let s = shipment();
        let a = assess(&j, &s.convoy, Facts::default());
        let ctx = DocContext {
            shipment: &s,
            jurisdiction: &j,
            assessment: &a,
            route: None,
            today: "2026-12-18",
        };
        let docs = build_all(&ctx);
        let ids: Vec<&str> = docs.iter().map(|d| d.id.as_str()).collect();
        assert!(
            ids.contains(&"zayava_pogodzhennya_marshrutu")
                && ids.contains(&"zayava_dozvil_na_rukh")
                && ids.contains(&"vidomist_vantazhu"),
            "{ids:?}"
        );
        for d in &docs {
            let md = d.to_markdown();
            assert!(md.contains("ЧЕРНЕТКА") || md.contains("DRAFT"), "{}", d.id);
            assert!(to_docx(d).is_ok());
        }
        let police = docs
            .iter()
            .find(|d| d.id == "zayava_dozvil_na_rukh")
            .unwrap()
            .to_markdown();
        assert!(police.contains("Супровід патрульним автомобілем"));
    }

    #[test]
    fn builds_generic_for_pl() {
        let j = Jurisdiction::builtin("PL").unwrap();
        let s = shipment();
        let a = assess(&j, &s.convoy, Facts::default());
        let ctx = DocContext {
            shipment: &s,
            jurisdiction: &j,
            assessment: &a,
            route: None,
            today: "2026-12-18",
        };
        let docs = build_all(&ctx);
        assert!(docs
            .iter()
            .any(|d| d.id == "application_pl" && d.lang == Lang::En));
    }
}
