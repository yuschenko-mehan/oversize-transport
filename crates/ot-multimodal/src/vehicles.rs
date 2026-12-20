//! Вагони й судна для перевезення вантажу та розрахунок їх завантаженого стану.
//!
//! Характеристики вагонів і суден беруться з їхніх паспортів — у файлі транспорту. Вбудованих
//! «типових» значень немає навмисно: висота підлоги платформи чи висота борту баржі різняться,
//! а від них залежить, чи пройде вантаж під мостом і контактною мережею.

use crate::rules::LoadingGauge;
use ot_core::{Cargo, Convoy, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WagonType {
    pub id: String,
    pub name: String,
    pub gauge_mm: u32,
    /// Висота підлоги (вантажної площадки) над головкою рейки, м.
    pub deck_height_m: f64,
    pub deck_length_m: f64,
    pub deck_width_m: f64,
    /// Вантажопідйомність, т.
    pub payload_t: f64,
    /// Маса тари, т.
    pub tare_t: f64,
    pub axles: u32,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VesselType {
    pub id: String,
    pub name: String,
    pub length_m: f64,
    pub beam_m: f64,
    /// Висота борту (від днища до палуби), м.
    pub hull_depth_m: f64,
    /// Осадка порожнем, м.
    pub light_draught_m: f64,
    /// Найбільша допустима осадка судна, м.
    pub max_draught_m: f64,
    pub payload_t: f64,
    /// Можна заїхати автопоїздом (рампа ро-ро на судні чи на причалі).
    #[serde(default)]
    pub roro: bool,
    /// Коефіцієнт повноти корпусу для оцінки осадки (баржа/понтон близькі до прямокутника).
    #[serde(default = "d_cb")]
    pub block_coefficient: f64,
    #[serde(default)]
    pub self_propelled: bool,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub note: String,
}

fn d_cb() -> f64 {
    0.85
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Vehicles {
    #[serde(default)]
    pub wagons: Vec<WagonType>,
    #[serde(default)]
    pub vessels: Vec<VesselType>,
}

impl Vehicles {
    pub fn load(path: &std::path::Path) -> Result<Self> {
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }
}

/// Вантаж на вагоні.
#[derive(Clone, Debug, Serialize)]
pub struct RailLoad {
    pub wagon: String,
    pub gauge_mm: u32,
    /// Висота верху вантажу над головкою рейки, м.
    pub top_m: f64,
    pub half_width_m: f64,
    pub gross_t: f64,
    pub axle_t: f64,
    /// Чи вміщується в габарит навантаження; `None` — габарит для країни не заданий.
    pub within_gauge: Option<bool>,
    /// Бокова (нижня й середня) зона негабаритності.
    pub lateral_out: bool,
    /// Верхня зона негабаритності.
    pub upper_out: bool,
    pub feasible: bool,
    pub notes: Vec<String>,
}

/// Перевіряє вантаж (прямокутник ширина × висота над підлогою) на вагоні проти габариту навантаження.
pub fn rail_load(cargo: &Cargo, w: &WagonType, gauge: Option<&LoadingGauge>) -> RailLoad {
    let top = w.deck_height_m + cargo.height_m;
    let hw = cargo.width_m / 2.0;
    let gross = w.tare_t + cargo.mass_t;
    let mut notes = Vec::new();
    let mut feasible = true;
    if cargo.mass_t > w.payload_t {
        feasible = false;
        notes.push(format!(
            "маса вантажу {:.1} т більша за вантажопідйомність вагона {:.1} т",
            cargo.mass_t, w.payload_t
        ));
    }
    if cargo.length_m > w.deck_length_m {
        notes.push(format!(
            "вантаж довший за підлогу ({:.1} > {:.1} м): потрібен вагон прикриття чи зчеп — умови дає залізниця",
            cargo.length_m, w.deck_length_m
        ));
    }
    if cargo.width_m > w.deck_width_m {
        notes.push(format!(
            "вантаж ширший за підлогу ({:.2} > {:.2} м) — перевірити спирання й кріплення",
            cargo.width_m, w.deck_width_m
        ));
    }
    let (within, lateral, upper) = match gauge {
        None => {
            notes.push(
                "габарит навантаження для цієї країни в правилах не заданий — потрібна перевірка управителем інфраструктури".into(),
            );
            (None, false, false)
        }
        Some(g) => {
            // перевіряємо всі висоти від підлоги до верху вантажу (контур + верх і низ вантажу)
            let mut hs: Vec<f64> = g
                .contour
                .iter()
                .map(|p| p[0])
                .filter(|h| *h >= w.deck_height_m && *h <= top)
                .collect();
            hs.push(w.deck_height_m);
            hs.push(top);
            let flat = g.flat_top_m();
            let mut lateral = false;
            let mut upper = false;
            for h in hs {
                if hw > g.half_width_at(h) + 1e-9 {
                    if h <= flat + 1e-9 {
                        lateral = true;
                    } else {
                        upper = true;
                    }
                }
            }
            if lateral {
                notes.push(format!(
                    "бокова негабаритність: напівширина {:.3} м більша за {:.3} м габариту «{}»",
                    hw,
                    g.max_half_width(),
                    g.name
                ));
            }
            if upper {
                notes.push(format!(
                    "верхня негабаритність: верх вантажу на {:.2} м над головкою рейки, а габарит «{}» звужується вище {:.2} м (до {:.2} м)",
                    top, g.name, flat, g.height_m()
                ));
            }
            (Some(!lateral && !upper), lateral, upper)
        }
    };
    RailLoad {
        wagon: w.name.clone(),
        gauge_mm: w.gauge_mm,
        top_m: top,
        half_width_m: hw,
        gross_t: gross,
        axle_t: gross / w.axles.max(1) as f64,
        within_gauge: within,
        lateral_out: lateral,
        upper_out: upper,
        feasible,
        notes,
    }
}

/// Як вантаж потрапляє на судно.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum VesselLoading {
    /// Автопоїзд заїжджає на судно (вантаж лишається на тралі).
    RoRo,
    /// Вантаж ставлять краном на палубу.
    Lifted,
}

#[derive(Clone, Debug, Serialize)]
pub struct WaterLoad {
    pub vessel: String,
    pub loading: VesselLoading,
    pub load_t: f64,
    /// Оцінка осадки з вантажем, м.
    pub draught_m: f64,
    /// Висота найвищої точки над водою, м.
    pub air_draught_m: f64,
    pub beam_m: f64,
    pub length_m: f64,
    pub feasible: bool,
    pub notes: Vec<String>,
}

/// Оцінка завантаженого стану судна. Осадка — за водотоннажністю в прісній воді:
/// приріст = маса / (1,0 т/м³ × довжина × ширина × коефіцієнт повноти). Це наближення для
/// порівняння варіантів; точну осадку й остійність дає власник судна.
pub fn water_load(
    cargo: &Cargo,
    convoy: &Convoy,
    v: &VesselType,
    loading: VesselLoading,
) -> WaterLoad {
    let (load_t, height, width, length) = match loading {
        VesselLoading::RoRo => (
            convoy.gross_mass_t,
            convoy.height_m,
            convoy.width_m,
            convoy.length_m,
        ),
        VesselLoading::Lifted => (cargo.mass_t, cargo.height_m, cargo.width_m, cargo.length_m),
    };
    let area = v.length_m * v.beam_m * v.block_coefficient.clamp(0.3, 1.0);
    let draught = v.light_draught_m + load_t / area.max(1.0);
    let air = (v.hull_depth_m - draught).max(0.0) + height;
    let mut notes = Vec::new();
    let mut feasible = true;
    if load_t > v.payload_t {
        feasible = false;
        notes.push(format!(
            "маса {load_t:.1} т більша за вантажопідйомність {:.1} т",
            v.payload_t
        ));
    }
    if draught > v.max_draught_m {
        feasible = false;
        notes.push(format!(
            "оцінка осадки {draught:.2} м більша за допустиму для судна {:.2} м",
            v.max_draught_m
        ));
    }
    if width > v.beam_m || length > v.length_m {
        feasible = false;
        notes.push(format!(
            "вантаж {length:.1} × {width:.2} м не вміщується на палубі {:.1} × {:.2} м",
            v.length_m, v.beam_m
        ));
    }
    if loading == VesselLoading::RoRo && !v.roro {
        feasible = false;
        notes.push("судно не пристосоване для заїзду автопоїзда".into());
    }
    notes.push(format!(
        "осадка {draught:.2} м і висота над водою {air:.2} м — наближена оцінка, уточнити у власника судна"
    ));
    WaterLoad {
        vessel: v.name.clone(),
        loading,
        load_t,
        draught_m: draught,
        air_draught_m: air,
        beam_m: v.beam_m,
        length_m: v.length_m,
        feasible,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::ModeRules;
    use ot_core::CargoKind;

    pub(crate) fn bulldozer() -> Cargo {
        Cargo {
            kind: CargoKind::Bulldozer,
            description: "тест".into(),
            length_m: 7.2,
            width_m: 3.9,
            height_m: 3.4,
            mass_t: 27.0,
            divisible: false,
            self_propelled: false,
            dangerous_goods: None,
        }
    }

    fn platform() -> WagonType {
        WagonType {
            id: "p".into(),
            name: "платформа (тест)".into(),
            gauge_mm: 1520,
            deck_height_m: 1.3,
            deck_length_m: 13.0,
            deck_width_m: 2.8,
            payload_t: 60.0,
            tare_t: 20.0,
            axles: 4,
            source: String::new(),
            note: String::new(),
        }
    }

    #[test]
    fn gauge_zones() {
        let ua = ModeRules::builtin("UA").unwrap();
        let g = ua.rail.unwrap().loading_gauge.unwrap();
        let w = platform();
        let b = rail_load(&bulldozer(), &w, Some(&g));
        assert!(b.feasible && b.lateral_out && b.upper_out);
        assert_eq!(b.within_gauge, Some(false));
        assert!((b.top_m - 4.7).abs() < 1e-9);
        assert_eq!(b.axle_t, 47.0 / 4.0);
        // вузький низький вантаж — у габариті
        let mut small = bulldozer();
        small.width_m = 2.4;
        small.height_m = 2.5;
        let s = rail_load(&small, &w, Some(&g));
        assert_eq!(s.within_gauge, Some(true));
        // вузький, але високий — лише верхня зона
        small.height_m = 3.4;
        let t = rail_load(&small, &w, Some(&g));
        assert!(!t.lateral_out && t.upper_out);
        // без габариту — невідомо
        assert_eq!(rail_load(&small, &w, None).within_gauge, None);
        let mut heavy = bulldozer();
        heavy.mass_t = 80.0;
        assert!(!rail_load(&heavy, &w, Some(&g)).feasible);
    }

    #[test]
    fn barge_draught_and_air_draught() {
        let v = VesselType {
            id: "b".into(),
            name: "баржа (тест)".into(),
            length_m: 60.0,
            beam_m: 12.0,
            hull_depth_m: 2.5,
            light_draught_m: 0.4,
            max_draught_m: 2.0,
            payload_t: 600.0,
            roro: true,
            block_coefficient: 0.85,
            self_propelled: false,
            source: String::new(),
            note: String::new(),
        };
        let convoy = ot_core::Convoy {
            tractor: "t".into(),
            tractor_plate: String::new(),
            trailer: None,
            trailer_plate: None,
            length_m: 19.5,
            width_m: 3.9,
            height_m: 4.3,
            gross_mass_t: 52.0,
            axles: vec![],
            front_overhang_m: 0.0,
            rear_overhang_m: 0.0,
            min_turn_radius_m: 13.0,
            max_speed_kmh: 40.0,
        };
        let r = water_load(&bulldozer(), &convoy, &v, VesselLoading::RoRo);
        assert!(r.feasible, "{:?}", r.notes);
        // 52 т / (60 × 12 × 0,85) ≈ 0,085 м
        assert!((r.draught_m - 0.485).abs() < 0.01, "{}", r.draught_m);
        assert!((r.air_draught_m - (2.5 - r.draught_m + 4.3)).abs() < 1e-9);
        let lifted = water_load(&bulldozer(), &convoy, &v, VesselLoading::Lifted);
        assert!(lifted.air_draught_m < r.air_draught_m);
        let no_roro = VesselType { roro: false, ..v };
        assert!(!water_load(&bulldozer(), &convoy, &no_roro, VesselLoading::RoRo).feasible);
    }
}
