//! Правила для залізниці, води, перевантаження й перешкод над шляхом — файли JSON у `rules/`.
//!
//! Числа беруться лише з джерел (`sources`); те, чого в джерелах немає, лишається `null`,
//! і тоді система каже «уточнити», а не підставляє власне значення.

use ot_core::{Error, Lang, Result, Units};
use ot_rules::{Jurisdiction, Limits, RequirementRule, Source};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoadingGauge {
    pub name: String,
    #[serde(default)]
    pub note: String,
    /// Пари (висота над головкою рейки, м; найбільша напівширина, м), за зростанням висоти.
    pub contour: Vec<[f64; 2]>,
    #[serde(default)]
    pub sources: Vec<String>,
}

impl LoadingGauge {
    /// Найбільша допустима напівширина на висоті `h` (лінійно між точками контуру); вище контуру — 0.
    pub fn half_width_at(&self, h: f64) -> f64 {
        let c = &self.contour;
        if c.is_empty() || h > c[c.len() - 1][0] + 1e-9 {
            return 0.0;
        }
        if h <= c[0][0] {
            return c[0][1];
        }
        for w in c.windows(2) {
            let ([h0, b0], [h1, b1]) = (w[0], w[1]);
            if h <= h1 + 1e-9 {
                if (h1 - h0).abs() < 1e-9 {
                    return b1.min(b0);
                }
                return b0 + (b1 - b0) * (h - h0) / (h1 - h0);
            }
        }
        0.0
    }

    pub fn max_half_width(&self) -> f64 {
        self.contour.iter().map(|p| p[1]).fold(0.0, f64::max)
    }

    /// Найвища точка, до якої діє найбільша напівширина (межа бокової й верхньої зон).
    pub fn flat_top_m(&self) -> f64 {
        let m = self.max_half_width();
        self.contour
            .iter()
            .filter(|p| (p[1] - m).abs() < 1e-9)
            .map(|p| p[0])
            .fold(0.0, f64::max)
    }

    pub fn height_m(&self) -> f64 {
        self.contour.last().map(|p| p[0]).unwrap_or(0.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContactWire {
    pub typical_m: Option<f64>,
    /// Найменша проєктна висота між опорами.
    pub min_m: f64,
    #[serde(default)]
    pub crossing_m: Option<f64>,
    /// Знижена з дозволу висота (змінний / постійний струм).
    #[serde(default)]
    pub reduced_ac_m: Option<f64>,
    #[serde(default)]
    pub reduced_dc_m: Option<f64>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RailRules {
    pub gauge_mm: u32,
    pub loading_gauge: Option<LoadingGauge>,
    pub contact_wire: Option<ContactWire>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WaterRules {
    pub bridge_safety_margin_m: f64,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OverheadRules {
    /// (до напруги, кВ; найменша висота проводу над дорогою, м) — лише довідка.
    #[serde(default)]
    pub road_wire_min_m: Vec<[f64; 2]>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub sources: Vec<String>,
}

impl OverheadRules {
    /// Проєктна найменша висота проводу над дорогою для напруги (довідка, не замінює замір).
    pub fn road_min_for(&self, kv: f64) -> Option<f64> {
        self.road_wire_min_m
            .iter()
            .find(|p| kv <= p[0] + 1e-9)
            .map(|p| p[1])
    }
}

/// Припущення для порівняння варіантів (не норми).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Assumptions {
    pub rail_speed_kmh: f64,
    pub water_speed_kmh: f64,
    pub crane_transfer_h: f64,
    pub ramp_transfer_h: f64,
    pub lock_passage_h: f64,
    /// Очікування подачі вагона / формування поїзда.
    pub rail_dispatch_h: f64,
    pub water_dispatch_h: f64,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModeRules {
    pub code: String,
    pub name: String,
    pub status: String,
    pub rail: Option<RailRules>,
    pub water: Option<WaterRules>,
    #[serde(default)]
    pub overhead: OverheadRules,
    pub assumptions: Assumptions,
    pub requirements: Vec<RequirementRule>,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub notes: Vec<String>,
}

const BUILTIN: &[(&str, &str)] = &[
    ("UA", include_str!("../rules/ua.json")),
    ("PL", include_str!("../rules/pl.json")),
    ("GENERIC", include_str!("../rules/generic.json")),
];

impl ModeRules {
    pub fn from_json(text: &str) -> Result<Self> {
        let r: ModeRules = serde_json::from_str(text)?;
        r.validate()?;
        Ok(r)
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::from_json(&std::fs::read_to_string(path)?)
    }

    pub fn builtin(code: &str) -> Result<Self> {
        let code = code.to_ascii_uppercase();
        BUILTIN
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, t)| Self::from_json(t))
            .unwrap_or_else(|| {
                Err(Error::NotFound(format!(
                    "правила режимів '{code}' не вбудовані; візьміть rules/generic.json як шаблон"
                )))
            })
    }

    pub fn source(&self, id: &str) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    fn validate(&self) -> Result<()> {
        let mut ids: Vec<&String> = self.requirements.iter().flat_map(|r| &r.sources).collect();
        if let Some(r) = &self.rail {
            if let Some(g) = &r.loading_gauge {
                if g.contour.windows(2).any(|w| w[1][0] < w[0][0]) {
                    return Err(Error::invalid(format!(
                        "{}: контур габариту має йти за зростанням висоти",
                        self.code
                    )));
                }
                ids.extend(&g.sources);
            }
            if let Some(c) = &r.contact_wire {
                ids.extend(&c.sources);
            }
        }
        if let Some(w) = &self.water {
            ids.extend(&w.sources);
        }
        ids.extend(&self.overhead.sources);
        for id in ids {
            if self.source(id).is_none() {
                return Err(Error::invalid(format!(
                    "{}: посилання на невідоме джерело '{id}'",
                    self.code
                )));
            }
        }
        Ok(())
    }

    /// Ці правила у вигляді юрисдикції — щоб Публіцист склав з них план дозволів разом з дорожніми.
    pub fn as_jurisdiction(&self, limits: &Limits, language: Lang) -> Jurisdiction {
        Jurisdiction {
            code: format!("{}-modes", self.code),
            name: self.name.clone(),
            language,
            units: Units::default(),
            status: self.status.clone(),
            limits: limits.clone(),
            requirements: self.requirements.clone(),
            sources: self.sources.clone(),
            notes: self.notes.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_parse_and_gauge_interpolates() {
        for c in ["UA", "pl", "Generic"] {
            let r = ModeRules::builtin(c).unwrap_or_else(|e| panic!("{c}: {e}"));
            assert!(r.status.contains("чернетка"));
            assert!(!r.requirements.is_empty());
        }
        assert!(ModeRules::builtin("XX").is_err());
        let ua = ModeRules::builtin("UA").unwrap();
        let g = ua.rail.as_ref().unwrap().loading_gauge.as_ref().unwrap();
        assert_eq!(g.max_half_width(), 1.625);
        assert_eq!(g.flat_top_m(), 4.0);
        assert_eq!(g.height_m(), 5.3);
        assert!((g.half_width_at(4.05) - 1.5865).abs() < 1e-6);
        assert_eq!(g.half_width_at(5.31), 0.0);
        assert_eq!(ua.overhead.road_min_for(110.0), Some(7.0));
        assert_eq!(ua.overhead.road_min_for(330.0), Some(8.5));
        assert_eq!(
            ua.rail
                .as_ref()
                .unwrap()
                .contact_wire
                .as_ref()
                .unwrap()
                .min_m,
            5.75
        );
        // невідоме джерело — помилка
        let bad = include_str!("../rules/generic.json").replace(
            r#""mandatory": true},"#,
            r#""mandatory": true, "sources": ["nope"]},"#,
        );
        assert!(ModeRules::from_json(&bad).is_err());
    }
}
