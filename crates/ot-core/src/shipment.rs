//! Опис перевезення: вантаж, автопоїзд, осі, учасники.

use serde::{Deserialize, Serialize};

/// Вид вантажу. Перелік відповідає основним напрямкам роботи.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CargoKind {
    /// Автокран (зазвичай рухається своїм ходом).
    TruckCrane,
    /// Труби, балки, довгомірні конструкції.
    Pipes,
    /// Будівельна техніка (екскаватори, катки, грейдери).
    ConstructionMachinery,
    /// Бульдозери.
    Bulldozer,
    /// Напіввійськова техніка для сафарі чи туризму (демілітаризована).
    TouringOffroadVehicle,
    /// Понтони, плавзасоби, секції наплавних мостів.
    Pontoon,
    /// Інше.
    Other(String),
}

impl CargoKind {
    pub fn label_uk(&self) -> String {
        match self {
            CargoKind::TruckCrane => "автокран".into(),
            CargoKind::Pipes => "труби / довгомірний вантаж".into(),
            CargoKind::ConstructionMachinery => "будівельна техніка".into(),
            CargoKind::Bulldozer => "бульдозер".into(),
            CargoKind::TouringOffroadVehicle => {
                "позашляхова (напіввійськова) техніка для туризму".into()
            }
            CargoKind::Pontoon => "понтон / плавзасіб".into(),
            CargoKind::Other(s) => s.clone(),
        }
    }
}

/// Вантаж окремо від автопоїзда.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cargo {
    pub kind: CargoKind,
    pub description: String,
    pub length_m: f64,
    pub width_m: f64,
    pub height_m: f64,
    pub mass_t: f64,
    /// Подільний вантаж (можна розібрати / перевезти частинами).
    #[serde(default)]
    pub divisible: bool,
    /// Техніка рухається своїм ходом (без трала).
    #[serde(default)]
    pub self_propelled: bool,
    /// Небезпечний вантаж (ADR), якщо є.
    #[serde(default)]
    pub dangerous_goods: Option<String>,
}

/// Одна вісь. `spacing_m` — відстань від попередньої осі (для першої — 0).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Axle {
    pub spacing_m: f64,
    pub load_t: f64,
    #[serde(default = "default_wheels")]
    pub wheels: u8,
    #[serde(default)]
    pub driving: bool,
}

fn default_wheels() -> u8 {
    4
}

/// Група осей: одиночна, здвоєна, строєна тощо.
#[derive(Clone, Debug, PartialEq)]
pub struct AxleGroup {
    pub axles: usize,
    pub total_load_t: f64,
    pub max_single_t: f64,
}

/// Автопоїзд у завантаженому стані — саме ці габарити перевіряються.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Convoy {
    pub tractor: String,
    #[serde(default)]
    pub tractor_plate: String,
    #[serde(default)]
    pub trailer: Option<String>,
    #[serde(default)]
    pub trailer_plate: Option<String>,
    pub length_m: f64,
    pub width_m: f64,
    /// Висота від поверхні дороги.
    pub height_m: f64,
    pub gross_mass_t: f64,
    pub axles: Vec<Axle>,
    /// На скільки вантаж виступає за передній габарит.
    #[serde(default)]
    pub front_overhang_m: f64,
    /// На скільки вантаж виступає за задній габарит.
    #[serde(default)]
    pub rear_overhang_m: f64,
    /// Мінімальний радіус повороту за зовнішнім габаритом.
    #[serde(default = "default_turn_radius")]
    pub min_turn_radius_m: f64,
    /// Найбільша допустима швидкість для цього поїзда.
    #[serde(default = "default_speed")]
    pub max_speed_kmh: f64,
}

fn default_turn_radius() -> f64 {
    12.5
}
fn default_speed() -> f64 {
    50.0
}

impl Convoy {
    /// Осі вважаються однією групою, якщо відстань між сусідніми не більша за `group_spacing_m`
    /// (в Україні — 2,5 м за п. 22.5 ПДР).
    pub fn axle_groups(&self, group_spacing_m: f64) -> Vec<AxleGroup> {
        let mut groups: Vec<AxleGroup> = Vec::new();
        for (i, a) in self.axles.iter().enumerate() {
            let join = i > 0 && a.spacing_m <= group_spacing_m;
            if join {
                let g = groups.last_mut().expect("група вже існує");
                g.axles += 1;
                g.total_load_t += a.load_t;
                g.max_single_t = g.max_single_t.max(a.load_t);
            } else {
                groups.push(AxleGroup {
                    axles: 1,
                    total_load_t: a.load_t,
                    max_single_t: a.load_t,
                });
            }
        }
        groups
    }

    pub fn max_axle_load_t(&self) -> f64 {
        self.axles.iter().map(|a| a.load_t).fold(0.0, f64::max)
    }

    pub fn axle_sum_t(&self) -> f64 {
        self.axles.iter().map(|a| a.load_t).sum()
    }

    /// Перевірка узгодженості даних, повертає список зауважень.
    pub fn sanity_issues(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, v) in [
            ("довжина", self.length_m),
            ("ширина", self.width_m),
            ("висота", self.height_m),
            ("маса", self.gross_mass_t),
        ] {
            if !(v.is_finite() && v > 0.0) {
                out.push(format!("{name} має бути додатним числом"));
            }
        }
        if self.axles.is_empty() {
            out.push("не вказано жодної осі".into());
        } else {
            let sum = self.axle_sum_t();
            let rel = (sum - self.gross_mass_t).abs() / self.gross_mass_t.max(1e-6);
            if rel > 0.03 {
                out.push(format!(
                    "сума навантажень на осі {sum:.1} т відрізняється від фактичної маси {:.1} т більш ніж на 3%",
                    self.gross_mass_t
                ));
            }
        }
        out
    }
}

/// Учасник перевезення (перевізник, вантажовідправник).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Party {
    pub name: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub email: String,
}

/// Повний опис перевезення.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Shipment {
    pub id: String,
    pub cargo: Cargo,
    pub convoy: Convoy,
    pub carrier: Party,
    #[serde(default)]
    pub consignor: Option<Party>,
    pub date_from: String,
    pub date_to: String,
    #[serde(default = "one")]
    pub trips: u32,
    /// Код юрисдикції, правила якої застосовувати (наприклад "UA", "PL").
    #[serde(default = "default_jurisdiction")]
    pub jurisdiction: String,
}

fn one() -> u32 {
    1
}
fn default_jurisdiction() -> String {
    "UA".into()
}

impl Shipment {
    pub fn load(path: &std::path::Path) -> crate::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convoy() -> Convoy {
        Convoy {
            tractor: "тягач".into(),
            tractor_plate: String::new(),
            trailer: None,
            trailer_plate: None,
            length_m: 20.0,
            width_m: 3.0,
            height_m: 4.2,
            gross_mass_t: 50.0,
            axles: vec![
                Axle {
                    spacing_m: 0.0,
                    load_t: 8.0,
                    wheels: 2,
                    driving: false,
                },
                Axle {
                    spacing_m: 3.6,
                    load_t: 10.5,
                    wheels: 4,
                    driving: true,
                },
                Axle {
                    spacing_m: 1.35,
                    load_t: 10.5,
                    wheels: 4,
                    driving: true,
                },
                Axle {
                    spacing_m: 6.0,
                    load_t: 7.0,
                    wheels: 8,
                    driving: false,
                },
                Axle {
                    spacing_m: 1.36,
                    load_t: 7.0,
                    wheels: 8,
                    driving: false,
                },
                Axle {
                    spacing_m: 1.36,
                    load_t: 7.0,
                    wheels: 8,
                    driving: false,
                },
            ],
            front_overhang_m: 0.0,
            rear_overhang_m: 1.0,
            min_turn_radius_m: 12.5,
            max_speed_kmh: 50.0,
        }
    }

    #[test]
    fn groups() {
        let g = convoy().axle_groups(2.5);
        assert_eq!(g.len(), 3);
        assert_eq!(g[1].axles, 2);
        assert!((g[1].total_load_t - 21.0).abs() < 1e-9);
        assert_eq!(g[2].axles, 3);
    }

    #[test]
    fn sanity() {
        let c = convoy();
        assert!(c.sanity_issues().is_empty(), "{:?}", c.sanity_issues());
        let mut bad = c.clone();
        bad.gross_mass_t = 70.0;
        assert_eq!(bad.sanity_issues().len(), 1);
    }
}
