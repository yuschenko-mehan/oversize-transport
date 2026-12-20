//! Види позначок, терміни дії й вимірювання.
//!
//! Навмисно відсутні: «безпечно / розміновано», блокпости, військова техніка, місця влучань.

use ot_core::{Error, Result};
use serde::{Deserialize, Serialize};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    /// ДТП на дорозі.
    Accident,
    /// Перешкода на проїзній частині (уламки, вантаж, дерево, техніка).
    Obstacle,
    /// Низький міст, шляхопровід, естакада.
    LowClearance,
    /// Низько провислі дроти.
    LowWires,
    /// Захисна сітка над дорогою (від дронів): низька висота й ширина проїзду під нею.
    OverheadNet,
    /// Гілки й крони дерев, що наросли над дорогою.
    OverhangingTrees,
    /// Вузький проїзд (звуження, бетонні блоки, огорожа).
    NarrowPassage,
    /// Обмеження маси (міст, тимчасова переправа).
    WeightLimit,
    /// Дорожні роботи.
    RoadWorks,
    /// Дорога закрита.
    RoadClosed,
    /// Затоплення, розмив, бездоріжжя.
    Flooding,
    /// Погане покриття, вибоїни, вирви (зокрема від вибухів — лише стан дороги, без подробиць про удар).
    BadSurface,
    /// Підозрілий предмет, можлива міна чи боєприпас. Лише попередження: «не заїжджати, повідомити 101/102».
    ExplosiveSuspected,
}

impl ReportKind {
    pub const ALL: [ReportKind; 13] = [
        ReportKind::Accident,
        ReportKind::Obstacle,
        ReportKind::LowClearance,
        ReportKind::LowWires,
        ReportKind::OverheadNet,
        ReportKind::OverhangingTrees,
        ReportKind::NarrowPassage,
        ReportKind::WeightLimit,
        ReportKind::RoadWorks,
        ReportKind::RoadClosed,
        ReportKind::Flooding,
        ReportKind::BadSurface,
        ReportKind::ExplosiveSuspected,
    ];

    pub fn code(&self) -> &'static str {
        match self {
            ReportKind::Accident => "accident",
            ReportKind::Obstacle => "obstacle",
            ReportKind::LowClearance => "low_clearance",
            ReportKind::LowWires => "low_wires",
            ReportKind::OverheadNet => "overhead_net",
            ReportKind::OverhangingTrees => "overhanging_trees",
            ReportKind::NarrowPassage => "narrow_passage",
            ReportKind::WeightLimit => "weight_limit",
            ReportKind::RoadWorks => "road_works",
            ReportKind::RoadClosed => "road_closed",
            ReportKind::Flooding => "flooding",
            ReportKind::BadSurface => "bad_surface",
            ReportKind::ExplosiveSuspected => "explosive_suspected",
        }
    }

    pub fn label_uk(&self) -> &'static str {
        match self {
            ReportKind::Accident => "аварія",
            ReportKind::Obstacle => "перешкода на дорозі",
            ReportKind::LowClearance => "низький міст / шляхопровід",
            ReportKind::LowWires => "низькі дроти",
            ReportKind::OverheadNet => "захисна сітка над дорогою",
            ReportKind::OverhangingTrees => "гілки над дорогою",
            ReportKind::NarrowPassage => "вузький проїзд",
            ReportKind::WeightLimit => "обмеження маси",
            ReportKind::RoadWorks => "дорожні роботи",
            ReportKind::RoadClosed => "дорога закрита",
            ReportKind::Flooding => "затоплення / розмив",
            ReportKind::BadSurface => "погане покриття, вирви",
            ReportKind::ExplosiveSuspected => "підозрілий предмет (можлива міна)",
        }
    }

    /// Що порадити водієві негабариту.
    pub fn advice_uk(&self) -> &'static str {
        match self {
            ReportKind::Accident | ReportKind::Obstacle => "можливе звуження чи зупинка руху, будьте готові до об'їзду",
            ReportKind::LowClearance | ReportKind::LowWires => "заміряйте висоту лідаром перед проїздом; якщо нижче за автопоїзд із запасом — СТОП",
            ReportKind::OverheadNet => "сітку не піднімайте й не рвіть самі: заміряйте висоту й ширину під нею лідаром, за потреби погодьте проїзд з тими, хто її встановив, або об'їдьте",
            ReportKind::OverhangingTrees => "заміряйте висоту під кронами лідаром; обрізку гілок погоджують з власником дороги, самі не ріжте",
            ReportKind::NarrowPassage => "перевірте ширину на місці, за потреби — об'їзд чи супровід",
            ReportKind::WeightLimit => "перевірте знаки й дозвіл: маса автопоїзда може перевищувати обмеження",
            ReportKind::RoadWorks => "можливе звуження, погодьте проїзд з підрядником",
            ReportKind::RoadClosed => "сплануйте об'їзд і уточніть у власника дороги",
            ReportKind::Flooding => "не заїжджайте у воду чи розмив без огляду, ґрунт може не витримати",
            ReportKind::BadSurface => "знизьте швидкість, перевірте прохід низькорамного трала",
            ReportKind::ExplosiveSuspected => "не заїжджайте і не наближайтеся, повідомте 101 або 102; позначка неперевірена, але ігнорувати її не можна",
        }
    }

    /// Найдовший дозволений термін дії.
    pub fn max_ttl_s(&self) -> i64 {
        match self {
            ReportKind::Accident => 12 * HOUR,
            ReportKind::Obstacle => DAY,
            ReportKind::RoadClosed | ReportKind::Flooding => 7 * DAY,
            ReportKind::ExplosiveSuspected => 14 * DAY,
            ReportKind::RoadWorks => 60 * DAY,
            ReportKind::BadSurface | ReportKind::NarrowPassage => 90 * DAY,
            ReportKind::LowClearance
            | ReportKind::LowWires
            | ReportKind::WeightLimit
            | ReportKind::OverheadNet
            | ReportKind::OverhangingTrees => 365 * DAY,
        }
    }

    /// Термін дії за замовчуванням.
    pub fn default_ttl_s(&self) -> i64 {
        match self {
            ReportKind::Accident => 3 * HOUR,
            ReportKind::Obstacle => 6 * HOUR,
            ReportKind::RoadClosed | ReportKind::Flooding => DAY,
            ReportKind::ExplosiveSuspected => 7 * DAY,
            ReportKind::RoadWorks => 14 * DAY,
            ReportKind::BadSurface | ReportKind::NarrowPassage => 30 * DAY,
            ReportKind::LowClearance
            | ReportKind::LowWires
            | ReportKind::WeightLimit
            | ReportKind::OverheadNet
            | ReportKind::OverhangingTrees => 90 * DAY,
        }
    }

    /// Незмінна інфраструктура (міст, дроти): точніше місце, але довша затримка перед поширенням.
    pub fn is_static(&self) -> bool {
        matches!(
            self,
            ReportKind::LowClearance
                | ReportKind::LowWires
                | ReportKind::OverheadNet
                | ReportKind::OverhangingTrees
                | ReportKind::NarrowPassage
                | ReportKind::WeightLimit
                | ReportKind::BadSurface
                | ReportKind::RoadWorks
        )
    }

    /// Чи можуть голоси інших приховати позначку. Підозрілий предмет — ні: лише термін дії.
    pub fn refutable(&self) -> bool {
        !matches!(self, ReportKind::ExplosiveSuspected)
    }

    /// Найширша видимість для цього виду. Захисні сітки показують, які дороги захищені, тому лише своїй групі.
    pub fn max_visibility(&self) -> crate::report::Visibility {
        match self {
            ReportKind::OverheadNet => crate::report::Visibility::Group,
            _ => crate::report::Visibility::Public,
        }
    }

    /// Які вимірювання доречні для цього виду.
    pub fn measure_units(&self) -> &'static [&'static str] {
        match self {
            ReportKind::LowClearance | ReportKind::LowWires => &["height_cm", "width_cm"],
            ReportKind::OverheadNet | ReportKind::OverhangingTrees => &["height_cm", "width_cm"],
            ReportKind::NarrowPassage => &["width_cm"],
            ReportKind::WeightLimit => &["mass_kg"],
            _ => &[],
        }
    }

    /// Перевірка набору вимірювань: лише доречні, кожне не більше одного разу.
    pub fn validate_measures(&self, ms: &[Measure]) -> Result<()> {
        let mut seen = Vec::new();
        for m in ms {
            m.validate(*self)?;
            if seen.contains(&m.unit()) {
                return Err(Error::invalid(format!(
                    "вимірювання {} вказано двічі",
                    m.unit()
                )));
            }
            seen.push(m.unit());
        }
        Ok(())
    }

    /// Розбір коду або української назви.
    pub fn parse(s: &str) -> Result<Self> {
        let t = s.trim().to_lowercase().replace(['-', ' '], "_");
        let alias = match t.as_str() {
            "аварія" | "дтп" => Some(ReportKind::Accident),
            "перешкода" => Some(ReportKind::Obstacle),
            "міст" | "шляхопровід" | "низький_міст" => {
                Some(ReportKind::LowClearance)
            }
            "дроти" | "лєп" | "леп" => Some(ReportKind::LowWires),
            "сітка" | "сітки" | "реб" | "реб_сітка" | "антидронова_сітка" | "захисна_сітка" => {
                Some(ReportKind::OverheadNet)
            }
            "дерева" | "гілки" | "крони" => Some(ReportKind::OverhangingTrees),
            "вузько" | "звуження" => Some(ReportKind::NarrowPassage),
            "маса" | "вага" => Some(ReportKind::WeightLimit),
            "ремонт" | "роботи" => Some(ReportKind::RoadWorks),
            "закрито" | "закрита" => Some(ReportKind::RoadClosed),
            "затоплення" | "вода" => Some(ReportKind::Flooding),
            "ями" | "вибоїни" | "покриття" | "вирва" | "вирви" => {
                Some(ReportKind::BadSurface)
            }
            "міна" | "вибухонебезпечне" | "підозрілий_предмет" => {
                Some(ReportKind::ExplosiveSuspected)
            }
            _ => None,
        };
        alias
            .or_else(|| Self::ALL.into_iter().find(|k| k.code() == t))
            .ok_or_else(|| {
                let codes: Vec<&str> = Self::ALL.iter().map(|k| k.code()).collect();
                Error::invalid(format!(
                    "невідомий вид позначки '{s}'; можливі: {}",
                    codes.join(", ")
                ))
            })
    }
}

/// Вимірювання на місці — цілі числа, щоб підпис не залежав від округлення дробів.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    HeightCm(u32),
    WidthCm(u32),
    MassKg(u32),
}

impl Measure {
    pub fn unit(&self) -> &'static str {
        match self {
            Measure::HeightCm(_) => "height_cm",
            Measure::WidthCm(_) => "width_cm",
            Measure::MassKg(_) => "mass_kg",
        }
    }

    pub fn describe_uk(&self) -> String {
        match self {
            Measure::HeightCm(v) => format!("висота {:.2} м", *v as f64 / 100.0),
            Measure::WidthCm(v) => format!("ширина {:.2} м", *v as f64 / 100.0),
            Measure::MassKg(v) => format!("до {:.1} т", *v as f64 / 1000.0),
        }
    }

    pub fn validate(&self, kind: ReportKind) -> Result<()> {
        if !kind.measure_units().contains(&self.unit()) {
            return Err(Error::invalid(format!(
                "вимірювання {} не підходить до виду '{}'",
                self.unit(),
                kind.label_uk()
            )));
        }
        let ok = match *self {
            Measure::HeightCm(v) => (150..=1500).contains(&v),
            Measure::WidthCm(v) => (150..=2000).contains(&v),
            Measure::MassKg(v) => (1_000..=500_000).contains(&v),
        };
        if ok {
            Ok(())
        } else {
            Err(Error::invalid(format!(
                "неправдоподібне вимірювання: {}",
                self.describe_uk()
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_codes_and_aliases() {
        assert_eq!(
            ReportKind::parse("low_clearance").unwrap(),
            ReportKind::LowClearance
        );
        assert_eq!(
            ReportKind::parse("Low clearance").unwrap(),
            ReportKind::LowClearance
        );
        assert_eq!(ReportKind::parse("ДТП").unwrap(), ReportKind::Accident);
        assert_eq!(
            ReportKind::parse("міна").unwrap(),
            ReportKind::ExplosiveSuspected
        );
        assert!(ReportKind::parse("безпечно").is_err());
        assert!(ReportKind::parse("блокпост").is_err());
        for k in ReportKind::ALL {
            assert_eq!(ReportKind::parse(k.code()).unwrap(), k);
            assert!(k.default_ttl_s() <= k.max_ttl_s());
        }
    }

    #[test]
    fn explosive_is_not_refutable() {
        assert!(!ReportKind::ExplosiveSuspected.refutable());
        assert!(ReportKind::Accident.refutable());
    }

    #[test]
    fn measures_checked() {
        assert!(Measure::HeightCm(420)
            .validate(ReportKind::LowClearance)
            .is_ok());
        assert!(Measure::HeightCm(420)
            .validate(ReportKind::Accident)
            .is_err());
        assert!(Measure::MassKg(42_000)
            .validate(ReportKind::LowClearance)
            .is_err());
        assert!(Measure::HeightCm(420)
            .validate(ReportKind::NarrowPassage)
            .is_err());
        assert!(Measure::HeightCm(20)
            .validate(ReportKind::LowClearance)
            .is_err());
        assert!(Measure::MassKg(40_000)
            .validate(ReportKind::WeightLimit)
            .is_ok());
        let net = [Measure::HeightCm(410), Measure::WidthCm(650)];
        assert!(ReportKind::OverheadNet.validate_measures(&net).is_ok());
        assert!(ReportKind::OverhangingTrees.validate_measures(&net).is_ok());
        assert!(ReportKind::OverheadNet
            .validate_measures(&[Measure::HeightCm(410), Measure::HeightCm(420)])
            .is_err());
        assert_eq!(
            ReportKind::parse("реб сітка").unwrap(),
            ReportKind::OverheadNet
        );
        assert_eq!(
            ReportKind::parse("гілки").unwrap(),
            ReportKind::OverhangingTrees
        );
        assert_eq!(
            ReportKind::OverheadNet.max_visibility(),
            crate::report::Visibility::Group
        );
    }
}
