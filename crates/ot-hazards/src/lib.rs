//! Небезпечні зони на маршруті.
//!
//! # Мінна безпека — головне правило
//!
//! Ця система **не виявляє мін** і **ніколи не вирішує, що ділянка безпечна**.
//! Вона лише:
//! 1. завантажує зони мінної небезпеки з офіційних джерел (мапа ДСНС, дані операторів розмінування),
//!    експортовані у GeoJSON;
//! 2. повністю виключає ці зони (з буфером) з маршруту — штрафом їх «перекупити» неможливо;
//! 3. попереджає, коли маршрут проходить поблизу, і нагадує, що карти можуть бути неповними.
//!
//! Відсутність зони на карті **не означає**, що там безпечно.

use ot_core::geo::{segment_ring_distance, Pt};
use ot_core::{Error, LatLon, LocalFrame, Result};
use ot_maps::geojson::{Feature, Geometry};
use serde::Serialize;

/// Обов'язкове попередження, яке показується в кожному звіті з маршрутом.
pub const MINE_DISCLAIMER: &str = "Програма не виявляє мін і не визначає ділянки як безпечні. \
Маршрут лише оминає відомі зони з офіційних карт мінної небезпеки, які можуть бути неповними або застарілими. \
Перед рейсом звірте маршрут з актуальною мапою ДСНС і місцевою військовою адміністрацією. \
У районах можливого забруднення не з'їжджайте з дорожнього покриття.";

/// Найменший допустимий буфер навколо мінних зон, м. Менше задати не можна.
pub const MIN_MINE_BUFFER_M: f64 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum HazardKind {
    /// Підтверджене мінне поле.
    MineConfirmed,
    /// Територія, потенційно забруднена вибухонебезпечними предметами.
    MineSuspected,
    /// Нерозірвані боєприпаси, вирви.
    Uxo,
    /// Ліс, лісосмуга (для великогабаритного транспорту — непроїзно).
    Forest,
    /// Насипи, вали, фортифікаційні споруди.
    Embankment,
    /// Окопи, протитанкові рови.
    Trench,
    /// Заборонений або закритий район (військовий об'єкт, блокпост тощо).
    Restricted,
    Other,
}

impl HazardKind {
    pub fn is_explosive(&self) -> bool {
        matches!(
            self,
            HazardKind::MineConfirmed | HazardKind::MineSuspected | HazardKind::Uxo
        )
    }

    pub fn parse(s: &str) -> HazardKind {
        match s.to_ascii_lowercase().as_str() {
            "mine_confirmed" | "minefield" | "мінне_поле" => HazardKind::MineConfirmed,
            "mine_suspected" | "mine" | "suspected" | "potential_mine" | "мінна_небезпека" => {
                HazardKind::MineSuspected
            }
            "uxo" | "ordnance" => HazardKind::Uxo,
            "forest" | "wood" | "ліс" => HazardKind::Forest,
            "embankment" | "berm" | "насип" => HazardKind::Embankment,
            "trench" | "ditch" | "окоп" | "рів" => HazardKind::Trench,
            "restricted" | "military" => HazardKind::Restricted,
            _ => HazardKind::Other,
        }
    }

    pub fn label_uk(&self) -> &'static str {
        match self {
            HazardKind::MineConfirmed => "мінне поле",
            HazardKind::MineSuspected => "потенційна мінна небезпека",
            HazardKind::Uxo => "нерозірвані боєприпаси",
            HazardKind::Forest => "ліс",
            HazardKind::Embankment => "насип / вал",
            HazardKind::Trench => "окоп / рів",
            HazardKind::Restricted => "закритий район",
            HazardKind::Other => "інша небезпека",
        }
    }
}

/// Як маршрутизатор ставиться до зони.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Treatment {
    /// Повністю виключити з маршруту разом з буфером.
    Exclude { buffer_m: f64 },
    /// Дозволити, але з множником вартості.
    Penalize { factor: f64, buffer_m: f64 },
    /// Лише попередити.
    Warn { buffer_m: f64 },
}

#[derive(Clone, Debug, Serialize)]
pub struct Policy {
    pub mine_buffer_m: f64,
    pub mine_warn_distance_m: f64,
    pub forest: Treatment,
    pub embankment: Treatment,
    pub trench: Treatment,
    pub restricted: Treatment,
    pub other: Treatment,
    /// Дані старші за цю кількість днів — попередження.
    pub max_data_age_days: i64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            mine_buffer_m: 100.0,
            mine_warn_distance_m: 1_000.0,
            forest: Treatment::Exclude { buffer_m: 0.0 },
            embankment: Treatment::Exclude { buffer_m: 10.0 },
            trench: Treatment::Exclude { buffer_m: 10.0 },
            restricted: Treatment::Exclude { buffer_m: 0.0 },
            other: Treatment::Warn { buffer_m: 50.0 },
            max_data_age_days: 30,
        }
    }
}

impl Policy {
    /// Обробка для виду небезпеки. Для вибухонебезпечних — завжди Exclude, не менше [`MIN_MINE_BUFFER_M`].
    pub fn treatment(&self, k: HazardKind) -> Treatment {
        if k.is_explosive() {
            return Treatment::Exclude {
                buffer_m: self.mine_buffer_m.max(MIN_MINE_BUFFER_M),
            };
        }
        match k {
            HazardKind::Forest => self.forest,
            HazardKind::Embankment => self.embankment,
            HazardKind::Trench => self.trench,
            HazardKind::Restricted => self.restricted,
            _ => self.other,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct HazardZone {
    pub id: String,
    pub kind: HazardKind,
    /// Кільця полігонів (зовнішні кільця; отвори для безпеки ігноруються — зона вважається суцільною).
    pub rings: Vec<Vec<LatLon>>,
    pub source: String,
    /// Дата даних у форматі РРРР-ММ-ДД.
    pub source_date: Option<String>,
    pub note: String,
}

impl HazardZone {
    fn from_feature(f: &Feature, n: usize) -> Option<Self> {
        let rings = match &f.geometry {
            Geometry::Polygon(r) => vec![r.first()?.clone()],
            Geometry::MultiPolygon(ps) => ps.iter().filter_map(|p| p.first().cloned()).collect(),
            _ => return None,
        };
        let kind = HazardKind::parse(&f.str_prop(&["kind", "type", "hazard"]).unwrap_or_default());
        Some(Self {
            id: f
                .id
                .clone()
                .or_else(|| f.str_prop(&["id"]))
                .unwrap_or_else(|| format!("zone-{n}")),
            kind,
            rings,
            source: f
                .str_prop(&["source"])
                .unwrap_or_else(|| "джерело не вказано".into()),
            source_date: f.str_prop(&["source_date", "date"]),
            note: f
                .str_prop(&["note", "name", "description"])
                .unwrap_or_default(),
        })
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SegmentHazard {
    /// Зони, через які проїзд заборонено.
    pub blocked_by: Vec<String>,
    /// Множник вартості (1.0 — без штрафу).
    pub cost_factor: f64,
    /// Найменша відстань до вибухонебезпечної зони, м.
    pub nearest_explosive_m: Option<f64>,
    pub warnings: Vec<String>,
}

/// Індекс небезпечних зон у локальній системі координат.
pub struct HazardIndex {
    pub zones: Vec<HazardZone>,
    pub policy: Policy,
    frame: LocalFrame,
    rings_xy: Vec<Vec<Vec<Pt>>>,
    bboxes: Vec<(f64, f64, f64, f64)>,
}

impl HazardIndex {
    pub fn new(zones: Vec<HazardZone>, policy: Policy, origin: LatLon) -> Self {
        let frame = LocalFrame::new(origin);
        let rings_xy: Vec<Vec<Vec<Pt>>> = zones
            .iter()
            .map(|z| {
                z.rings
                    .iter()
                    .map(|r| r.iter().map(|p| frame.to_xy(p)).collect())
                    .collect()
            })
            .collect();
        let bboxes = rings_xy
            .iter()
            .map(|rs| {
                rs.iter()
                    .flatten()
                    .fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| {
                        (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
                    })
            })
            .collect();
        Self {
            zones,
            policy,
            frame,
            rings_xy,
            bboxes,
        }
    }

    pub fn empty(origin: LatLon) -> Self {
        Self::new(Vec::new(), Policy::default(), origin)
    }

    pub fn from_features(features: &[Feature], policy: Policy, origin: LatLon) -> Result<Self> {
        let zones: Vec<HazardZone> = features
            .iter()
            .enumerate()
            .filter_map(|(i, f)| HazardZone::from_feature(f, i))
            .collect();
        if zones.is_empty() && !features.is_empty() {
            return Err(Error::invalid(
                "у файлі небезпечних зон немає жодного полігона",
            ));
        }
        Ok(Self::new(zones, policy, origin))
    }

    pub fn load(path: &std::path::Path, policy: Policy, origin: LatLon) -> Result<Self> {
        let (f, _) = ot_maps::geojson::load(path)?;
        Self::from_features(&f, policy, origin)
    }

    pub fn explosive_zone_count(&self) -> usize {
        self.zones.iter().filter(|z| z.kind.is_explosive()).count()
    }

    fn distance(&self, zi: usize, a: Pt, b: Pt) -> f64 {
        self.rings_xy[zi]
            .iter()
            .map(|r| segment_ring_distance(a, b, r))
            .fold(f64::INFINITY, f64::min)
    }

    /// Оцінка відрізка дороги (кілька точок).
    pub fn evaluate_polyline(&self, line: &[LatLon]) -> SegmentHazard {
        let pts: Vec<Pt> = line.iter().map(|p| self.frame.to_xy(p)).collect();
        let mut out = SegmentHazard {
            cost_factor: 1.0,
            ..Default::default()
        };
        let (mut lx0, mut ly0, mut lx1, mut ly1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in &pts {
            lx0 = lx0.min(p.0);
            ly0 = ly0.min(p.1);
            lx1 = lx1.max(p.0);
            ly1 = ly1.max(p.1);
        }
        let reach = self
            .policy
            .mine_warn_distance_m
            .max(self.policy.mine_buffer_m)
            + 10.0;
        for (zi, z) in self.zones.iter().enumerate() {
            let b = self.bboxes[zi];
            if b.0 > lx1 + reach || b.2 < lx0 - reach || b.1 > ly1 + reach || b.3 < ly0 - reach {
                continue;
            }
            let d = pts
                .windows(2)
                .map(|w| self.distance(zi, w[0], w[1]))
                .fold(f64::INFINITY, f64::min);
            if z.kind.is_explosive() {
                out.nearest_explosive_m = Some(out.nearest_explosive_m.map_or(d, |x| x.min(d)));
            }
            match self.policy.treatment(z.kind) {
                Treatment::Exclude { buffer_m } if d <= buffer_m => {
                    out.blocked_by.push(z.id.clone())
                }
                Treatment::Penalize { factor, buffer_m } if d <= buffer_m => {
                    out.cost_factor *= factor.max(1.0)
                }
                Treatment::Warn { buffer_m } if d <= buffer_m => {
                    out.warnings
                        .push(format!("{} «{}» за {:.0} м", z.kind.label_uk(), z.id, d))
                }
                _ => {}
            }
            if z.kind.is_explosive()
                && d <= self.policy.mine_warn_distance_m
                && d > self.policy.mine_buffer_m.max(MIN_MINE_BUFFER_M)
            {
                out.warnings.push(format!(
                    "{} «{}» за {:.0} м від дороги: не з'їжджати з покриття, не зупинятися на узбіччі",
                    z.kind.label_uk(),
                    z.id,
                    d
                ));
            }
        }
        out
    }

    /// Попередження про якість даних: немає дат, дані застарілі, немає мінних зон узагалі.
    /// `today` — РРРР-ММ-ДД.
    pub fn data_warnings(&self, today: &str) -> Vec<String> {
        let mut w = Vec::new();
        if self.explosive_zone_count() == 0 {
            w.push("Не завантажено жодної зони мінної небезпеки. Це не означає, що їх немає — завантажте актуальні офіційні дані.".into());
        }
        for z in self.zones.iter().filter(|z| z.kind.is_explosive()) {
            match &z.source_date {
                None => w.push(format!(
                    "Зона «{}»: не вказана дата даних (джерело: {})",
                    z.id, z.source
                )),
                Some(d) => {
                    if let (Some(a), Some(b)) = (days(d), days(today)) {
                        if b - a > self.policy.max_data_age_days {
                            w.push(format!(
                                "Зона «{}»: дані від {d}, старші за {} днів — оновіть",
                                z.id, self.policy.max_data_age_days
                            ));
                        }
                    }
                }
            }
        }
        w
    }
}

/// Дні від умовної епохи для дати РРРР-ММ-ДД (для порівняння віку даних).
fn days(s: &str) -> Option<i64> {
    let mut it = s.get(..10)?.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    // алгоритм дня від епохи (Howard Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(lat: f64, lon: f64, d: f64) -> Vec<LatLon> {
        vec![
            LatLon::new(lat, lon),
            LatLon::new(lat, lon + d),
            LatLon::new(lat + d, lon + d),
            LatLon::new(lat + d, lon),
            LatLon::new(lat, lon),
        ]
    }

    fn zone(id: &str, kind: HazardKind, ring: Vec<LatLon>) -> HazardZone {
        HazardZone {
            id: id.into(),
            kind,
            rings: vec![ring],
            source: "тест".into(),
            source_date: Some("2026-12-10".into()),
            note: String::new(),
        }
    }

    #[test]
    fn mines_always_excluded_even_if_policy_says_warn() {
        let o = LatLon::new(50.0, 30.0);
        let policy = Policy {
            mine_buffer_m: 0.0,
            ..Default::default()
        };
        // спроба послабити буфер нижче мінімуму
        assert_eq!(
            policy.treatment(HazardKind::MineSuspected),
            Treatment::Exclude {
                buffer_m: MIN_MINE_BUFFER_M
            }
        );
        let idx = HazardIndex::new(
            vec![zone(
                "m1",
                HazardKind::MineSuspected,
                square(50.0, 30.0, 0.01),
            )],
            policy,
            o,
        );
        // дорога, що проходить за 30 м від зони, — заблокована мінімальним буфером
        let lat = 50.0 - 30.0 / 111_195.0;
        let h = idx.evaluate_polyline(&[LatLon::new(lat, 29.99), LatLon::new(lat, 30.02)]);
        assert_eq!(h.blocked_by, vec!["m1".to_string()]);
        // дорога через зону — заблокована
        let h = idx.evaluate_polyline(&[LatLon::new(50.005, 29.99), LatLon::new(50.005, 30.02)]);
        assert!(!h.blocked_by.is_empty());
    }

    #[test]
    fn warns_near_mines_and_ignores_far() {
        let o = LatLon::new(50.0, 30.0);
        let idx = HazardIndex::new(
            vec![zone(
                "m1",
                HazardKind::MineSuspected,
                square(50.0, 30.0, 0.01),
            )],
            Policy::default(),
            o,
        );
        let lat = 50.0 - 500.0 / 111_195.0;
        let h = idx.evaluate_polyline(&[LatLon::new(lat, 29.99), LatLon::new(lat, 30.02)]);
        assert!(h.blocked_by.is_empty());
        assert!(h.warnings.iter().any(|w| w.contains("не з'їжджати")));
        assert!((h.nearest_explosive_m.unwrap() - 500.0).abs() < 5.0);
        let far = 50.0 - 5_000.0 / 111_195.0;
        let h = idx.evaluate_polyline(&[LatLon::new(far, 29.99), LatLon::new(far, 30.02)]);
        assert!(h.warnings.is_empty() && h.blocked_by.is_empty());
    }

    #[test]
    fn data_age_and_missing() {
        let o = LatLon::new(50.0, 30.0);
        assert!(!HazardIndex::empty(o).data_warnings("2026-12-18").is_empty());
        let mut z = zone("m1", HazardKind::MineConfirmed, square(50.0, 30.0, 0.01));
        z.source_date = Some("2026-10-01".into());
        let idx = HazardIndex::new(vec![z], Policy::default(), o);
        assert!(idx
            .data_warnings("2026-12-18")
            .iter()
            .any(|w| w.contains("старші")));
        assert_eq!(days("2026-12-18").unwrap() - days("2026-12-17").unwrap(), 1);
        assert_eq!(days("2027-03-01").unwrap() - days("2027-02-28").unwrap(), 1);
    }

    #[test]
    fn forest_excluded_by_default() {
        let o = LatLon::new(50.0, 30.0);
        let idx = HazardIndex::new(
            vec![zone("f", HazardKind::Forest, square(50.0, 30.0, 0.01))],
            Policy::default(),
            o,
        );
        let h = idx.evaluate_polyline(&[LatLon::new(50.005, 29.99), LatLon::new(50.005, 30.02)]);
        assert_eq!(h.blocked_by, vec!["f".to_string()]);
    }
}
