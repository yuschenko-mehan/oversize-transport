//! Мала мова умов для правил: `{"any":[{"gt":["width_m",3.5]},{"flag":"rail_crossing"}]}`.

use crate::facts::Facts;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    Always,
    Never,
    Any(Vec<Condition>),
    All(Vec<Condition>),
    Not(Box<Condition>),
    Gt(String, f64),
    Ge(String, f64),
    Lt(String, f64),
    Flag(String),
}

impl Condition {
    /// Обчислення умови. Невідомий числовий факт вважається відсутнім (умова хибна).
    pub fn eval(&self, f: &Facts) -> bool {
        match self {
            Condition::Always => true,
            Condition::Never => false,
            Condition::Any(v) => v.iter().any(|c| c.eval(f)),
            Condition::All(v) => v.iter().all(|c| c.eval(f)),
            Condition::Not(c) => !c.eval(f),
            Condition::Gt(k, x) => f.num(k).is_some_and(|v| v > *x),
            Condition::Ge(k, x) => f.num(k).is_some_and(|v| v >= *x),
            Condition::Lt(k, x) => f.num(k).is_some_and(|v| v < *x),
            Condition::Flag(k) => f.flag(k),
        }
    }

    /// Людський опис умови (для звітів).
    pub fn describe(&self) -> String {
        match self {
            Condition::Always => "завжди".into(),
            Condition::Never => "ніколи".into(),
            Condition::Any(v) => v
                .iter()
                .map(|c| c.describe())
                .collect::<Vec<_>>()
                .join(" або "),
            Condition::All(v) => v
                .iter()
                .map(|c| c.describe())
                .collect::<Vec<_>>()
                .join(" і "),
            Condition::Not(c) => format!("не ({})", c.describe()),
            Condition::Gt(k, x) => format!("{} > {x}", fact_label(k)),
            Condition::Ge(k, x) => format!("{} ≥ {x}", fact_label(k)),
            Condition::Lt(k, x) => format!("{} < {x}", fact_label(k)),
            Condition::Flag(k) => fact_label(k).to_string(),
        }
    }
}

pub fn fact_label(k: &str) -> &str {
    match k {
        "width_m" => "ширина, м",
        "height_m" => "висота, м",
        "length_m" => "довжина, м",
        "gross_mass_t" => "фактична маса, т",
        "max_axle_t" => "найбільше навантаження на вісь, т",
        "rear_overhang_m" => "звис ззаду, м",
        "front_overhang_m" => "звис спереду, м",
        "regions" => "кількість областей на маршруті",
        "oversize" => "великогабаритний",
        "overweight" => "великоваговий",
        "crosses_regions" => "маршрут через кілька областей",
        "rail_crossing" => "є залізничний переїзд",
        "bridge" => "є мости/шляхопроводи",
        "power_line" => "є перетин ЛЕП/контактної мережі",
        "near_mine_zone" => "маршрут поблизу зон мінної небезпеки",
        "urban" => "проїзд вулицями населених пунктів",
        "dangerous_goods" => "небезпечний вантаж",
        "self_propelled" => "техніка своїм ходом",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_eval() {
        let c: Condition = serde_json::from_str(
            r#"{"any":[{"gt":["width_m",3.5]},{"all":[{"flag":"rail_crossing"},{"gt":["height_m",4.5]}]}]}"#,
        )
        .unwrap();
        let mut f = Facts::default();
        f.set("width_m", 3.0);
        f.set("height_m", 4.6);
        assert!(!c.eval(&f));
        f.set_flag("rail_crossing", true);
        assert!(c.eval(&f));
        let always: Condition = serde_json::from_str(r#""always""#).unwrap();
        assert!(always.eval(&f));
        assert!(c.describe().contains("ширина"));
    }

    #[test]
    fn unknown_fact_is_false() {
        let c = Condition::Gt("nope".into(), 1.0);
        assert!(!c.eval(&Facts::default()));
    }
}
