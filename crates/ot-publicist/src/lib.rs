//! Публіцист: з оцінки перевезення складає план отримання дозволів у форматі DANTE —
//! «куди / що / чому саме там / ризики / наступний крок» і топ-3 найважливіших кроків.
//! Працює для кількох юрисдикцій (міжнародний маршрут). Усе — чернетка для перевірки.

use ot_rules::{Assessment, Jurisdiction, RequirementKind};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct SourceRef {
    pub title: String,
    pub url: String,
    pub checked: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PermitItem {
    pub jurisdiction: String,
    pub id: String,
    pub kind: RequirementKind,
    pub what: String,
    pub authority: String,
    pub where_to_apply: String,
    pub why_there: String,
    pub because: String,
    pub lead_time_days: u32,
    pub risks: Vec<String>,
    pub next_step: String,
    pub mandatory: bool,
    pub documents: Vec<String>,
    pub sources: Vec<SourceRef>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PermitPlan {
    pub items: Vec<PermitItem>,
    /// Індекси в `items`.
    pub top3: Vec<usize>,
    /// Орієнтовна кількість робочих днів до найранішої дати перевезення.
    pub earliest_start_working_days: u32,
    pub status_notes: Vec<String>,
    pub exceedances: Vec<String>,
}

fn stage(k: &RequirementKind) -> u8 {
    match k {
        RequirementKind::Safety => 0,
        RequirementKind::RouteApproval
        | RequirementKind::LocalApproval
        | RequirementKind::UtilitiesApproval
        | RequirementKind::RailwayApproval
        | RequirementKind::StructureSurvey => 1,
        RequirementKind::Permit => 2,
        RequirementKind::PoliceEscort | RequirementKind::CoverVehicle => 3,
        RequirementKind::Marking | RequirementKind::Notice | RequirementKind::Other => 4,
    }
}

/// План для однієї або кількох юрисдикцій (у порядку проходження маршруту).
pub fn plan(parts: &[(&Jurisdiction, &Assessment)]) -> PermitPlan {
    let mut items = Vec::new();
    let mut notes = Vec::new();
    let mut exceedances = Vec::new();
    for (j, a) in parts {
        notes.push(format!("{} ({}): {}", j.name, j.code, j.status));
        for e in &a.exceedances {
            exceedances.push(format!(
                "{}: {} {:.2} при допустимих {:.2}",
                j.code, e.parameter, e.value, e.limit
            ));
        }
        for t in &a.requirements {
            let r = &t.rule;
            items.push(PermitItem {
                jurisdiction: j.code.clone(),
                id: r.id.clone(),
                kind: r.kind.clone(),
                what: r.title.clone(),
                authority: r.authority.clone(),
                where_to_apply: r.where_to_apply.clone(),
                why_there: r.why_there.clone(),
                because: t.because.clone(),
                lead_time_days: r.lead_time_days.unwrap_or(0),
                risks: r.risks.clone(),
                next_step: r.next_step.clone(),
                mandatory: r.mandatory,
                documents: r.documents.clone(),
                sources: r
                    .sources
                    .iter()
                    .filter_map(|s| j.source(s))
                    .map(|s| SourceRef {
                        title: s.title.clone(),
                        url: s.url.clone(),
                        checked: s.checked.clone(),
                    })
                    .collect(),
            });
        }
    }
    items.sort_by_key(|i| (stage(&i.kind), !i.mandatory));
    // найраніша дата: погодження паралельно, потім дозвіл, потім супровід; юрисдикції паралельно
    let mut earliest = 0;
    for (j, _) in parts {
        let mut by_stage = [0u32; 5];
        for i in items
            .iter()
            .filter(|i| i.jurisdiction == j.code && i.mandatory)
        {
            let s = stage(&i.kind) as usize;
            by_stage[s] = by_stage[s].max(i.lead_time_days);
        }
        earliest = earliest.max(by_stage.iter().sum());
    }
    // топ-3: безпека першою, далі обов'язкові з найдовшим строком
    let mut idx: Vec<usize> = (0..items.len()).filter(|&i| items[i].mandatory).collect();
    idx.sort_by_key(|&i| {
        let it = &items[i];
        let safety_first = if it.kind == RequirementKind::Safety {
            0
        } else {
            1
        };
        (
            safety_first,
            std::cmp::Reverse(it.lead_time_days),
            stage(&it.kind),
        )
    });
    let top3 = idx.into_iter().take(3).collect();
    PermitPlan {
        items,
        top3,
        earliest_start_working_days: earliest,
        status_notes: notes,
        exceedances,
    }
}

impl PermitPlan {
    /// Звіт у форматі Публіциста (Markdown, українською).
    pub fn to_markdown(&self, title: &str) -> String {
        let mut s = format!("# {title}\n\n> ЧЕРНЕТКА для перевірки. Не є юридичною консультацією. Перевірте чинні вимоги в кожному органі.\n\n");
        if !self.exceedances.is_empty() {
            s.push_str("## Що перевищено\n\n");
            for e in &self.exceedances {
                s.push_str(&format!("- {e}\n"));
            }
            s.push('\n');
        }
        s.push_str(&format!(
            "Орієнтовно найраніше перевезення — через **{} робочих днів** після подання заяв (якщо все погодять без зауважень).\n\n",
            self.earliest_start_working_days
        ));
        s.push_str("## Топ-3\n\n");
        for (n, &i) in self.top3.iter().enumerate() {
            let it = &self.items[i];
            s.push_str(&format!(
                "{}. **{}** ({}) — {}\n",
                n + 1,
                it.what,
                it.jurisdiction,
                it.next_step
            ));
        }
        s.push_str("\n## Усі кроки\n\n");
        for (n, it) in self.items.iter().enumerate() {
            s.push_str(&format!(
                "### {}. {} {}\n\n",
                n + 1,
                it.what,
                if it.mandatory {
                    ""
                } else {
                    "(рекомендовано)"
                }
            ));
            s.push_str(&format!(
                "- **Куди:** {} — {}\n",
                it.authority, it.where_to_apply
            ));
            s.push_str(&format!("- **Що:** {}\n", it.what));
            s.push_str(&format!("- **Чому саме там:** {}\n", it.why_there));
            s.push_str(&format!("- **Коли потрібно:** {}\n", it.because));
            if it.lead_time_days > 0 {
                s.push_str(&format!(
                    "- **Строк:** подати щонайменше за {} дн.\n",
                    it.lead_time_days
                ));
            }
            if !it.risks.is_empty() {
                s.push_str(&format!("- **Ризики:** {}\n", it.risks.join("; ")));
            }
            s.push_str(&format!("- **Наступний крок:** {}\n", it.next_step));
            for src in &it.sources {
                s.push_str(&format!(
                    "- Джерело: [{}]({}) (перевірено {})\n",
                    src.title, src.url, src.checked
                ));
            }
            s.push('\n');
        }
        s.push_str("## Статус правил\n\n");
        for n in &self.status_notes {
            s.push_str(&format!("- {n}\n"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ot_core::{Axle, Convoy};
    use ot_rules::{assess, Facts, RouteFacts};

    fn wide() -> Convoy {
        Convoy {
            tractor: "t".into(),
            tractor_plate: String::new(),
            trailer: None,
            trailer_plate: None,
            length_m: 21.0,
            width_m: 3.9,
            height_m: 4.3,
            gross_mass_t: 48.0,
            axles: (0..6)
                .map(|i| Axle {
                    spacing_m: if i == 0 { 0.0 } else { 1.4 },
                    load_t: 8.0,
                    wheels: 4,
                    driving: i < 3,
                })
                .collect(),
            front_overhang_m: 0.0,
            rear_overhang_m: 0.0,
            min_turn_radius_m: 12.0,
            max_speed_kmh: 50.0,
        }
    }

    #[test]
    fn plan_ua_and_pl() {
        let ua = Jurisdiction::builtin("UA").unwrap();
        let pl = Jurisdiction::builtin("PL").unwrap();
        let facts = Facts::default().with_route(&RouteFacts {
            regions: vec!["Київська".into(), "Львівська".into()],
            near_mine_zone: true,
            ..Default::default()
        });
        let a_ua = assess(&ua, &wide(), facts.clone());
        let a_pl = assess(&pl, &wide(), facts);
        let p = plan(&[(&ua, &a_ua), (&pl, &a_pl)]);
        assert!(p
            .items
            .iter()
            .any(|i| i.jurisdiction == "PL" && i.id == "pl_permit"));
        assert_eq!(p.items[p.top3[0]].kind, RequirementKind::Safety);
        assert_eq!(p.top3.len(), 3);
        // погодження маршруту раніше за дозвіл поліції
        let pos = |id: &str| p.items.iter().position(|i| i.id == id).unwrap();
        assert!(pos("ua_route_approval") < pos("ua_police_permit"));
        assert!(p.earliest_start_working_days >= 14);
        let md = p.to_markdown("План дозволів");
        assert!(md.contains("Чому саме там") && md.contains("Топ-3") && md.contains("ЧЕРНЕТКА"));
    }
}
