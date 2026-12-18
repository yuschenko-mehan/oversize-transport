//! Опис юрисдикції (країни/регіону) з файлу JSON.

use crate::condition::Condition;
use ot_core::{Error, Lang, Result, Units};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Допустимі значення, понад які перевезення стає великогабаритним/великоваговим.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Limits {
    pub width_m: f64,
    pub height_m: f64,
    pub length_m: f64,
    pub gross_mass_t: f64,
    pub single_axle_t: f64,
    pub tandem_t: f64,
    pub tridem_t: f64,
    /// Осі в одній групі, якщо відстань між ними не більша.
    pub group_spacing_m: f64,
    pub rear_overhang_m: f64,
    /// Мінімальний запас по висоті під спорудами (для маршрутизації).
    #[serde(default = "d_height_margin")]
    pub clearance_height_margin_m: f64,
    /// Мінімальний запас по ширині (сумарно на обидва боки).
    #[serde(default = "d_width_margin")]
    pub clearance_width_margin_m: f64,
}

fn d_height_margin() -> f64 {
    0.1
}
fn d_width_margin() -> f64 {
    0.5
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequirementKind {
    Permit,
    RouteApproval,
    LocalApproval,
    UtilitiesApproval,
    RailwayApproval,
    StructureSurvey,
    CoverVehicle,
    PoliceEscort,
    Marking,
    Safety,
    Notice,
    Other,
}

/// Одне правило: що отримати, в кого, де і коли воно потрібне.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RequirementRule {
    pub id: String,
    pub kind: RequirementKind,
    pub title: String,
    pub authority: String,
    pub where_to_apply: String,
    pub why_there: String,
    pub when: Condition,
    #[serde(default)]
    pub lead_time_days: Option<u32>,
    #[serde(default)]
    pub risks: Vec<String>,
    pub next_step: String,
    #[serde(default = "yes")]
    pub mandatory: bool,
    /// Ідентифікатори джерел з `sources`.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Шаблони документів, які генеруються для цього кроку.
    #[serde(default)]
    pub documents: Vec<String>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub title: String,
    pub url: String,
    /// Коли джерело перевірено.
    pub checked: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Jurisdiction {
    pub code: String,
    pub name: String,
    pub language: Lang,
    #[serde(default)]
    pub units: Units,
    /// Статус перевірки: для всіх вбудованих правил — "чернетка".
    pub status: String,
    pub limits: Limits,
    pub requirements: Vec<RequirementRule>,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub notes: Vec<String>,
}

const BUILTIN: &[(&str, &str)] = &[
    ("UA", include_str!("../jurisdictions/ua.json")),
    ("PL", include_str!("../jurisdictions/pl.json")),
    ("GENERIC", include_str!("../jurisdictions/generic.json")),
];

impl Jurisdiction {
    pub fn from_json(text: &str) -> Result<Self> {
        let j: Jurisdiction = serde_json::from_str(text)?;
        j.validate()?;
        Ok(j)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::from_json(&std::fs::read_to_string(path)?)
    }

    /// Вбудована юрисдикція за кодом (UA, PL, GENERIC).
    pub fn builtin(code: &str) -> Result<Self> {
        let code = code.to_ascii_uppercase();
        BUILTIN
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, t)| Self::from_json(t))
            .unwrap_or_else(|| {
                Err(Error::NotFound(format!(
                    "юрисдикція '{code}' не вбудована; візьміть generic.json як шаблон і передайте файл"
                )))
            })
    }

    pub fn builtin_codes() -> Vec<&'static str> {
        BUILTIN.iter().map(|(c, _)| *c).collect()
    }

    pub fn source(&self, id: &str) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    fn validate(&self) -> Result<()> {
        let l = &self.limits;
        for (n, v) in [
            ("width_m", l.width_m),
            ("height_m", l.height_m),
            ("length_m", l.length_m),
            ("gross_mass_t", l.gross_mass_t),
            ("single_axle_t", l.single_axle_t),
        ] {
            if !(v.is_finite() && v > 0.0) {
                return Err(Error::invalid(format!(
                    "{}: ліміт {n} має бути додатним",
                    self.code
                )));
            }
        }
        for r in &self.requirements {
            for s in &r.sources {
                if self.source(s).is_none() {
                    return Err(Error::invalid(format!(
                        "{}: правило '{}' посилається на невідоме джерело '{s}'",
                        self.code, r.id
                    )));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_parse() {
        for code in Jurisdiction::builtin_codes() {
            let j = Jurisdiction::builtin(code).unwrap_or_else(|e| panic!("{code}: {e}"));
            assert!(!j.requirements.is_empty(), "{code}");
            assert!(j.status.to_lowercase().contains("чернетка") || j.status.contains("draft"));
        }
        assert!(Jurisdiction::builtin("XX").is_err());
    }

    #[test]
    fn ua_limits() {
        let j = Jurisdiction::builtin("ua").unwrap();
        assert_eq!(j.limits.width_m, 2.6);
        assert_eq!(j.limits.height_m, 4.0);
        assert_eq!(j.language, Lang::Uk);
    }
}
