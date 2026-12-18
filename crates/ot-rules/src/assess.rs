//! Оцінка перевезення за правилами юрисдикції.

use crate::facts::Facts;
use crate::jurisdiction::{Jurisdiction, RequirementRule};
use ot_core::Convoy;

#[derive(Clone, Debug)]
pub struct Exceedance {
    pub parameter: String,
    pub value: f64,
    pub limit: f64,
    /// true — тонни, false — метри.
    pub is_mass: bool,
}

#[derive(Clone, Debug)]
pub struct TriggeredRequirement {
    pub rule: RequirementRule,
    /// Чому спрацювало (опис умови).
    pub because: String,
}

#[derive(Clone, Debug)]
pub struct Assessment {
    pub jurisdiction: String,
    pub oversize: bool,
    pub overweight: bool,
    pub exceedances: Vec<Exceedance>,
    pub requirements: Vec<TriggeredRequirement>,
    pub data_issues: Vec<String>,
    pub facts: Facts,
}

impl Assessment {
    pub fn needs_permit(&self) -> bool {
        self.oversize || self.overweight
    }
}

fn group_limit(j: &Jurisdiction, axles: usize) -> f64 {
    let l = &j.limits;
    match axles {
        1 => l.single_axle_t,
        2 => l.tandem_t,
        3 => l.tridem_t,
        n => l.tridem_t / 3.0 * n as f64,
    }
}

/// Порівнює автопоїзд з лімітами і визначає потрібні дозволи.
/// `facts` має містити факти маршруту (див. [`Facts::with_route`]), якщо вони відомі.
pub fn assess(j: &Jurisdiction, convoy: &Convoy, facts: Facts) -> Assessment {
    let l = &j.limits;
    let mut ex = Vec::new();
    let mut push = |p: &str, v: f64, lim: f64, is_mass: bool| {
        if v > lim + 1e-9 {
            ex.push(Exceedance {
                parameter: p.to_string(),
                value: v,
                limit: lim,
                is_mass,
            });
            true
        } else {
            false
        }
    };
    let mut oversize = false;
    oversize |= push("ширина", convoy.width_m, l.width_m, false);
    oversize |= push("висота", convoy.height_m, l.height_m, false);
    oversize |= push("довжина", convoy.length_m, l.length_m, false);
    oversize |= push(
        "звис ззаду",
        convoy.rear_overhang_m,
        l.rear_overhang_m,
        false,
    );
    let mut overweight = push("фактична маса", convoy.gross_mass_t, l.gross_mass_t, true);
    for (i, g) in convoy.axle_groups(l.group_spacing_m).iter().enumerate() {
        let name = match g.axles {
            1 => format!("одиночна вісь (група {})", i + 1),
            2 => format!("здвоєні осі (група {})", i + 1),
            3 => format!("строєні осі (група {})", i + 1),
            n => format!("група з {n} осей (група {})", i + 1),
        };
        overweight |= push(&name, g.total_load_t, group_limit(j, g.axles), true);
    }

    let mut facts = facts;
    for (k, v) in Facts::from_convoy(convoy).numeric_pairs() {
        if facts.num(&k).is_none() {
            facts.set(&k, v);
        }
    }
    facts.set_flag("oversize", oversize);
    facts.set_flag("overweight", overweight);

    let requirements = j
        .requirements
        .iter()
        .filter(|r| r.when.eval(&facts))
        .map(|r| TriggeredRequirement {
            rule: r.clone(),
            because: r.when.describe(),
        })
        .collect();

    Assessment {
        jurisdiction: j.code.clone(),
        oversize,
        overweight,
        exceedances: ex,
        requirements,
        data_issues: convoy.sanity_issues(),
        facts,
    }
}

impl Facts {
    fn numeric_pairs(&self) -> Vec<(String, f64)> {
        [
            "width_m",
            "height_m",
            "length_m",
            "gross_mass_t",
            "max_axle_t",
            "rear_overhang_m",
            "front_overhang_m",
        ]
        .iter()
        .filter_map(|k| self.num(k).map(|v| (k.to_string(), v)))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::RouteFacts;
    use ot_core::Axle;

    fn convoy(width: f64, height: f64, len: f64, axle: f64, n: usize) -> Convoy {
        let mut axles = vec![Axle {
            spacing_m: 0.0,
            load_t: axle,
            wheels: 2,
            driving: false,
        }];
        for _ in 1..n {
            axles.push(Axle {
                spacing_m: 3.0,
                load_t: axle,
                wheels: 4,
                driving: true,
            });
        }
        Convoy {
            tractor: "t".into(),
            tractor_plate: String::new(),
            trailer: None,
            trailer_plate: None,
            length_m: len,
            width_m: width,
            height_m: height,
            gross_mass_t: axle * n as f64,
            axles,
            front_overhang_m: 0.0,
            rear_overhang_m: 0.0,
            min_turn_radius_m: 12.0,
            max_speed_kmh: 50.0,
        }
    }

    fn ids(a: &Assessment) -> Vec<&str> {
        a.requirements.iter().map(|r| r.rule.id.as_str()).collect()
    }

    #[test]
    fn normal_truck_needs_nothing_special() {
        let j = Jurisdiction::builtin("UA").unwrap();
        let a = assess(&j, &convoy(2.5, 3.9, 16.0, 8.0, 4), Facts::default());
        assert!(!a.needs_permit());
        assert!(!ids(&a).contains(&"ua_police_permit"));
    }

    #[test]
    fn wide_load_needs_permit_cover_and_police() {
        let j = Jurisdiction::builtin("UA").unwrap();
        let facts = Facts::default().with_route(&RouteFacts {
            regions: vec!["Київська".into(), "Житомирська".into()],
            rail_crossings: 1,
            ..Default::default()
        });
        let a = assess(&j, &convoy(3.9, 4.6, 20.0, 9.0, 5), facts);
        assert!(a.oversize);
        let ids = ids(&a);
        for id in [
            "ua_police_permit",
            "ua_route_approval",
            "ua_cover_vehicle",
            "ua_police_escort",
            "ua_utilities",
            "ua_railway",
        ] {
            assert!(ids.contains(&id), "{id} не спрацював: {ids:?}");
        }
    }

    #[test]
    fn heavy_axles_flagged() {
        let j = Jurisdiction::builtin("UA").unwrap();
        let a = assess(&j, &convoy(2.55, 3.8, 14.0, 12.5, 5), Facts::default());
        assert!(a.overweight);
        assert!(a.exceedances.iter().any(|e| e.parameter.contains("вісь")));
        assert!(ids(&a).contains(&"ua_structures_survey"));
    }

    #[test]
    fn poland_is_stricter_on_width() {
        let j = Jurisdiction::builtin("PL").unwrap();
        let a = assess(&j, &convoy(2.58, 3.9, 15.0, 8.0, 4), Facts::default());
        assert!(a.oversize);
    }
}
