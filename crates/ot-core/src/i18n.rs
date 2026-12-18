//! Мова інтерфейсу та звітів. Документи для органів пишуться мовою юрисдикції.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Uk,
    En,
    Pl,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Lang> {
        match s.to_ascii_lowercase().as_str() {
            "uk" | "ua" => Some(Lang::Uk),
            "en" => Some(Lang::En),
            "pl" => Some(Lang::Pl),
            _ => None,
        }
    }

    /// Переклад службових рядків. Невідомий ключ повертається як є.
    pub fn t(&self, key: &'static str) -> &'static str {
        let row = MESSAGES.iter().find(|(k, _, _, _)| *k == key);
        match (row, self) {
            (Some((_, uk, _, _)), Lang::Uk) => uk,
            (Some((_, _, en, _)), Lang::En) => en,
            (Some((_, _, _, pl)), Lang::Pl) => pl,
            (None, _) => key,
        }
    }
}

const MESSAGES: &[(&str, &str, &str, &str)] = &[
    (
        "draft",
        "ЧЕРНЕТКА — перевірте перед поданням",
        "DRAFT — verify before submitting",
        "PROJEKT — sprawdź przed złożeniem",
    ),
    ("route", "Маршрут", "Route", "Trasa"),
    ("length", "Довжина", "Length", "Długość"),
    ("width", "Ширина", "Width", "Szerokość"),
    ("height", "Висота", "Height", "Wysokość"),
    ("mass", "Фактична маса", "Gross mass", "Masa całkowita"),
    ("axle", "Навантаження на вісь", "Axle load", "Nacisk osi"),
    (
        "permits",
        "Дозволи й погодження",
        "Permits and approvals",
        "Zezwolenia i uzgodnienia",
    ),
    ("warnings", "Попередження", "Warnings", "Ostrzeżenia"),
    (
        "no_route",
        "Маршрут не знайдено",
        "No route found",
        "Nie znaleziono trasy",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translate() {
        assert_eq!(Lang::En.t("route"), "Route");
        assert_eq!(Lang::Uk.t("route"), "Маршрут");
        assert_eq!(Lang::Pl.t("unknown_key"), "unknown_key");
        assert_eq!(Lang::parse("UA"), Some(Lang::Uk));
    }
}
