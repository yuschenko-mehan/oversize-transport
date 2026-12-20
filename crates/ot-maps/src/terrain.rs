//! Місцевість поза дорогою за відкритими супутниковими даними і OpenStreetMap.
//!
//! * Покрив землі — ESA WorldCover 10 м (2021, Sentinel-1/2): ліс, чагарник, луки, рілля, забудова,
//!   голий ґрунт чи пісок, вода, болото.
//! * Вода й паводки — JRC Global Surface Water 30 м (Landsat, 1984–2021): як часто місце було під водою
//!   (`occurrence`, %) і скільки місяців на рік (`seasonality`). Так видно заплави, що весною стають болотом.
//! * Вологість зараз (необов'язково) — індекс NDMI зі знімка Sentinel-2, який користувач сам експортує
//!   (наприклад, у Copernicus Browser) як GeoTIFF у градусах WGS84.
//! * Рови, канави, насипи, струмки, окопи, огорожі — лінії з OpenStreetMap (`terrain.geojson` після імпорту):
//!   на супутниковій карті 10 м їх не видно.
//!
//! Що на цій роздільності **не видно** — [`LIMITS_UK`]: такі місця перевіряє лідар у дорозі.
//! Поле чи луки ніколи не стають «безпечними»: найкраще, що каже ця система, — «умовно проїзно».

use crate::bbox::BBox;
use crate::changes::{ChangeKind, ChangeMeta};
use crate::geojson::{self, Geometry};
use crate::raster::RasterSet;
use ot_core::{LatLon, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Клас покриву ESA WorldCover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum LandClass {
    Tree,
    Shrub,
    Grass,
    Crop,
    BuiltUp,
    Bare,
    SnowIce,
    Water,
    Wetland,
    Mangrove,
    Moss,
}

impl LandClass {
    pub fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            10 => Self::Tree,
            20 => Self::Shrub,
            30 => Self::Grass,
            40 => Self::Crop,
            50 => Self::BuiltUp,
            60 => Self::Bare,
            70 => Self::SnowIce,
            80 => Self::Water,
            90 => Self::Wetland,
            95 => Self::Mangrove,
            100 => Self::Moss,
            _ => return None,
        })
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Tree => 10,
            Self::Shrub => 20,
            Self::Grass => 30,
            Self::Crop => 40,
            Self::BuiltUp => 50,
            Self::Bare => 60,
            Self::SnowIce => 70,
            Self::Water => 80,
            Self::Wetland => 90,
            Self::Mangrove => 95,
            Self::Moss => 100,
        }
    }

    pub fn label_uk(self) -> &'static str {
        match self {
            Self::Tree => "ліс / лісосмуга",
            Self::Shrub => "чагарник",
            Self::Grass => "луки, трава",
            Self::Crop => "рілля, поле",
            Self::BuiltUp => "забудова",
            Self::Bare => "голий ґрунт, пісок",
            Self::SnowIce => "сніг і лід",
            Self::Water => "вода",
            Self::Wetland => "болото, заболочені луки",
            Self::Mangrove => "мангри",
            Self::Moss => "мох, лишайник",
        }
    }

    /// Вода чи болото: м'який ґрунт, узбіччя не тримає важку техніку.
    pub fn is_wet(self) -> bool {
        matches!(self, Self::Water | Self::Wetland | Self::Mangrove)
    }
}

/// Вода за даними JRC Global Surface Water.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct WaterInfo {
    /// Як часто тут була вода у 1984–2021, %.
    pub occurrence_pct: Option<u8>,
    /// Скільки місяців на рік тут вода.
    pub months: Option<u8>,
}

impl WaterInfo {
    /// Місце бувало під водою: заплава, паводок, сезонне болото.
    pub fn flood_prone(&self, min_occurrence_pct: u8) -> bool {
        self.occurrence_pct
            .is_some_and(|o| o > 0 && o >= min_occurrence_pct)
            || self.months.is_some_and(|m| m >= 1)
    }

    /// Вода майже завжди (річка, озеро).
    pub fn permanent(&self) -> bool {
        self.months.is_some_and(|m| m >= 10) || self.occurrence_pct.is_some_and(|o| o >= 75)
    }
}

/// Лінія чи ділянка з OpenStreetMap, яку не перетинають поза дорогою.
#[derive(Clone, Debug, Serialize)]
pub struct Obstacle {
    pub kind: String,
    /// Звідки: "OpenStreetMap" після імпорту або інше (власні позначки, демо).
    pub source: String,
    /// Лінії (рів, насип) або кільця полігона (болото, водойма).
    pub parts: Vec<Vec<LatLon>>,
    pub area: bool,
}

/// Зміна після 2021 року за свіжим знімком Sentinel-2.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChangeInfo {
    pub kind: ChangeKind,
    /// Дати знімків «до» і «після» (РРРР-ММ-ДД).
    pub before: String,
    pub after: String,
}

impl ChangeInfo {
    /// «ліс зник… (знімок 2025-08-31, порівняно з 2021-08-15) — перевірити, могло змінитися»
    pub fn describe(&self) -> String {
        format!(
            "{} (знімок {}, порівняно з {}) — перевірити, могло змінитися",
            self.kind.label_uk(),
            self.after,
            self.before
        )
    }
}

/// Усе, що відомо про точку поза дорогою.
#[derive(Clone, Debug, Default, Serialize)]
pub struct TerrainCell {
    pub class: Option<LandClass>,
    pub water: WaterInfo,
    /// Індекс вологості NDMI (−1…1) зі знімка Sentinel-2, якщо його завантажено.
    pub ndmi: Option<f32>,
    /// Що змінилося після 2021 року (якщо знімки змін завантажено і місце не під хмарою).
    pub change: Option<ChangeInfo>,
}

/// Чи можна проїхати клітинкою поза дорогою.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Passability {
    Blocked(String),
    /// Лише після огляду: `cost` — у скільки разів «дорожчий» метр, ніж по дорозі.
    Conditional {
        cost: f64,
        note: String,
    },
}

impl Passability {
    pub fn cost(&self) -> Option<f64> {
        match self {
            Passability::Blocked(_) => None,
            Passability::Conditional { cost, .. } => Some(*cost),
        }
    }
}

/// Правила проїзду поза дорогою для негабариту.
#[derive(Clone, Debug, Serialize)]
pub struct OffroadPolicy {
    pub grass_cost: f64,
    pub crop_cost: f64,
    pub bare_cost: f64,
    pub built_cost: f64,
    pub moss_cost: f64,
    /// Від якої частоти води (JRC, %) місце вважається заплавою.
    pub flood_occurrence_pct: u8,
    /// Чи виключати заплави й сезонно затоплені місця (за замовчуванням так).
    pub block_flood_prone: bool,
    /// NDMI, з якого ґрунт уважається перезволоженим.
    pub wet_ndmi: f32,
}

impl Default for OffroadPolicy {
    fn default() -> Self {
        Self {
            grass_cost: 2.0,
            crop_cost: 2.5,
            bare_cost: 1.8,
            built_cost: 4.0,
            moss_cost: 3.0,
            flood_occurrence_pct: 5,
            block_flood_prone: true,
            wet_ndmi: 0.35,
        }
    }
}

impl OffroadPolicy {
    pub fn passability(&self, c: &TerrainCell) -> Passability {
        use LandClass::*;
        use Passability::*;
        let Some(class) = c.class else {
            return Blocked("немає даних покриву".into());
        };
        // свіжий знімок показав зміну: карта 2021 року тут уже не про те, що є
        if let Some(ch) = c.change.as_ref().filter(|ch| ch.kind.is_change()) {
            return Blocked(ch.describe());
        }
        if c.water.permanent() {
            return Blocked("вода (JRC)".into());
        }
        if self.block_flood_prone && c.water.flood_prone(self.flood_occurrence_pct) {
            return Blocked("заплава: бувала під водою (JRC)".into());
        }
        let (cost, note) = match class {
            Tree => return Blocked(class.label_uk().into()),
            Shrub => return Blocked("чагарник: корчування й пні".into()),
            Water | Wetland | Mangrove | SnowIce => return Blocked(class.label_uk().into()),
            Grass => (self.grass_cost, "луки: несуча здатність ґрунту невідома"),
            Crop => (
                self.crop_cost,
                "поле: потрібна згода власника, після дощу непроїзне",
            ),
            Bare => (self.bare_cost, "голий ґрунт або пісок: можна загрузнути"),
            BuiltUp => (self.built_cost, "забудова: лише подвір'ями й проїздами"),
            Moss => (self.moss_cost, "мох: м'який ґрунт"),
        };
        if c.ndmi.is_some_and(|n| n >= self.wet_ndmi) {
            return Conditional {
                cost: cost * 3.0,
                note: format!(
                    "{note}; за знімком Sentinel-2 перезволожено (NDMI {:.2})",
                    c.ndmi.unwrap_or_default()
                ),
            };
        }
        Conditional {
            cost,
            note: note.into(),
        }
    }
}

/// Чого не видно на цих даних. Ці рядки йдуть у кожен звіт, де використано покрив землі.
pub const LIMITS_UK: &[&str] = &[
    "Покрив землі ESA WorldCover має клітинку 10 м і знятий у 2021 році, до повномасштабної війни: нових окопів, вирв, бліндажів, зруйнованих мостів і загороджень після 2022 року в ньому немає. Пошук змін за свіжими знімками Sentinel-2 (20 м, `oversize maps changes`) бачить лише великі зміни — вирубки, пожежі, знищену рослинність, нову чи зниклу воду — і лише там, де обидва знімки без хмар; окремих вирв, окопів і руйнувань, менших за кілька клітинок, він не бачить.",
    "На 10 м не видно ровів і канав (1–3 м завширшки), окопів, вирв від снарядів, ям, пнів, каміння, дротів, загорож і м'якого ґрунту під травою; рельєф Copernicus 30 м не показує насипів і виїмок, вужчих за 30–60 м, і містить дерева й будинки.",
    "Рови, канави, насипи й окопи, позначені в OpenStreetMap, враховано лише там, де їх хтось наніс на карту; відсутність у карті не означає, що їх немає.",
    "Поза дорогою їхати лише кроком з увімкненим лідаром і зупинятися на кожне виявлене заглиблення чи насип; поле, луки чи узбіччя не перевірені на вибухонебезпечні предмети — без акту обстеження не заїжджати. Система не виявляє мін.",
];

/// Шари місцевості, завантажені з теки даних.
#[derive(Debug, Default)]
pub struct Terrain {
    pub landcover: RasterSet,
    pub occurrence: RasterSet,
    pub seasonality: RasterSet,
    pub moisture: RasterSet,
    /// Зміни після 2021 року (`changes/` після `oversize maps changes`) і опис кожного файлу.
    pub changes: RasterSet,
    pub change_meta: Vec<ChangeMeta>,
    pub obstacles: Vec<Obstacle>,
    pub obstacles_source: Option<PathBuf>,
}

impl Terrain {
    /// Тека даних (як після `oversize maps fetch --landcover --water`):
    /// `landcover/` (WorldCover), `water/` (`occurrence*`, `seasonality*`), `moisture/` (NDMI, необов'язково).
    pub fn load_dir(root: &Path, bbox: Option<&BBox>) -> Result<Self> {
        let sub = |name: &str, filter: Option<&str>| -> Result<RasterSet> {
            let d = root.join(name);
            if d.is_dir() {
                RasterSet::load_dir(&d, filter, bbox)
            } else {
                Ok(RasterSet::default())
            }
        };
        let (changes, change_meta) = Self::load_changes(&root.join("changes"), bbox)?;
        let t = Self {
            landcover: sub("landcover", None)?,
            occurrence: sub("water", Some("occurrence"))?,
            seasonality: sub("water", Some("seasonality"))?,
            moisture: sub("moisture", None)?,
            changes,
            change_meta,
            obstacles: Vec::new(),
            obstacles_source: None,
        };
        if t.landcover.is_empty() {
            return Err(ot_core::Error::NotFound(format!(
                "у {} немає карти покриву для цієї ділянки (очікується landcover/*.tif; завантажте: oversize maps fetch --landcover --water)",
                root.display()
            )));
        }
        Ok(t)
    }

    /// Файли змін з описами (`<назва>.json` поруч). Файл без опису пропускається: без дат знімків
    /// зміну не можна чесно показати.
    fn load_changes(dir: &Path, bbox: Option<&BBox>) -> Result<(RasterSet, Vec<ChangeMeta>)> {
        let mut pairs = Vec::new();
        if dir.is_dir() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| crate::raster::raster_ext(p).is_some())
                .collect();
            files.sort();
            for f in files {
                let Ok(m) = ChangeMeta::load(&f.with_extension("json")) else {
                    continue;
                };
                let s = RasterSet::open_file(&f)?;
                if bbox.is_none_or(|b| s.bounds().intersects(b)) {
                    pairs.push((s, m));
                }
            }
        }
        // свіжіші знімки першими: де тайли перекриваються, береться новіший
        pairs.sort_by(|a, b| b.1.after.date.cmp(&a.1.after.date));
        let (sources, meta): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
        Ok((RasterSet { sources }, meta))
    }

    /// Лінії й ділянки з OpenStreetMap (`terrain.geojson` після `oversize maps import`).
    pub fn load_obstacles(&mut self, path: &Path, bbox: Option<&BBox>) -> Result<usize> {
        let (features, _) = geojson::load(path)?;
        let keep = |pts: &[LatLon]| bbox.is_none_or(|b| pts.iter().any(|p| b.contains(p)));
        for f in features {
            let kind = f
                .str_prop(&["kind"])
                .unwrap_or_else(|| "перешкода (OSM)".into());
            let source = f.str_prop(&["source"]).unwrap_or_else(|| "невідомо".into());
            let (parts, area) = match f.geometry {
                Geometry::LineString(l) => (vec![l], false),
                Geometry::MultiLineString(m) => (m, false),
                Geometry::Polygon(r) => (r, true),
                Geometry::MultiPolygon(m) => (m.into_iter().flatten().collect(), true),
                Geometry::Point(_) => continue,
            };
            if parts.iter().any(|p| keep(p)) {
                self.obstacles.push(Obstacle {
                    kind,
                    source,
                    parts,
                    area,
                });
            }
        }
        self.obstacles_source = Some(path.to_path_buf());
        Ok(self.obstacles.len())
    }

    /// Відомості про багато точок одразу (плитки кожного шару читаються один раз).
    pub fn cells(&self, pts: &[LatLon]) -> Result<Vec<TerrainCell>> {
        let lc = self.landcover.values(pts)?;
        let oc = if self.occurrence.is_empty() {
            vec![None; pts.len()]
        } else {
            self.occurrence.values(pts)?
        };
        let se = if self.seasonality.is_empty() {
            vec![None; pts.len()]
        } else {
            self.seasonality.values(pts)?
        };
        let mo = if self.moisture.is_empty() {
            vec![None; pts.len()]
        } else {
            self.moisture.values(pts)?
        };
        let ch = if self.changes.is_empty() {
            vec![None; pts.len()]
        } else {
            self.changes.values_src(pts)?
        };
        Ok((0..pts.len())
            .map(|i| TerrainCell {
                class: lc[i].and_then(|v| LandClass::from_code(v as u8)),
                water: WaterInfo {
                    // у файлах JRC 255 — немає даних
                    occurrence_pct: oc[i].filter(|v| *v <= 100.0).map(|v| v as u8),
                    months: se[i].filter(|v| *v <= 12.0).map(|v| v as u8),
                },
                ndmi: mo[i].filter(|v| (-1.0..=1.0).contains(v)),
                change: ch[i].and_then(|(v, si)| {
                    let m = &self.change_meta[si];
                    ChangeKind::from_code(v as u8).map(|kind| ChangeInfo {
                        kind,
                        before: m.before.date.clone(),
                        after: m.after.date.clone(),
                    })
                }),
            })
            .collect())
    }

    pub fn cell(&self, p: &LatLon) -> Result<TerrainCell> {
        Ok(self.cells(std::slice::from_ref(p))?.remove(0))
    }

    /// Обов'язкові підписи джерел для звітів, схем і документів.
    pub fn attribution(&self) -> Vec<String> {
        use crate::attribution as a;
        let mut v = vec![a::WORLDCOVER.to_string()];
        if !self.occurrence.is_empty() || !self.seasonality.is_empty() {
            v.push(a::JRC_GSW.to_string());
        }
        if !self.moisture.is_empty() {
            v.push(a::SENTINEL2.to_string());
        }
        // підпис береться з опису файлу змін: там роки справжніх знімків (або позначка демо-даних)
        for s in self.change_meta.iter().flat_map(|m| m.attribution.iter()) {
            if !v.contains(s) {
                v.push(s.clone());
            }
        }
        if self.obstacles.iter().any(|o| o.source == "OpenStreetMap") {
            v.push(a::OSM.to_string());
        }
        v
    }

    /// Що завантажено (для звітів).
    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![format!(
            "покрив землі: {} (≈{:.0} м)",
            self.landcover.names().join(", "),
            self.landcover.cell_m().unwrap_or(0.0)
        )];
        if !self.occurrence.is_empty() || !self.seasonality.is_empty() {
            v.push(format!(
                "вода й паводки: {}",
                [self.occurrence.names(), self.seasonality.names()]
                    .concat()
                    .join(", ")
            ));
        }
        if !self.moisture.is_empty() {
            v.push(format!(
                "вологість NDMI: {}",
                self.moisture.names().join(", ")
            ));
        }
        if !self.change_meta.is_empty() {
            let list: Vec<String> = self
                .change_meta
                .iter()
                .map(|m| format!("{} ({} → {})", m.tile, m.before.date, m.after.date))
                .collect();
            v.push(format!(
                "зміни після 2021 за Sentinel-2: {}",
                list.join(", ")
            ));
        }
        if !self.obstacles.is_empty() {
            v.push(format!(
                "рови, насипи, струмки, огорожі (OpenStreetMap чи власні позначки): {}",
                self.obstacles.len()
            ));
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn fixture_dir() -> PathBuf {
        // тека з тими самими назвами, що й після `maps fetch`, але з вирізками з tests/fixtures
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let dir = std::env::temp_dir().join(format!(
            "ot_terrain_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        for (from, to) in [
            ("worldcover_irpin_excerpt.tif", "landcover/worldcover.tif"),
            ("gsw_occurrence_irpin_excerpt.tif", "water/occurrence.tif"),
            ("gsw_seasonality_irpin_excerpt.tif", "water/seasonality.tif"),
        ] {
            let d = dir.join(to);
            std::fs::create_dir_all(d.parent().unwrap()).unwrap();
            std::fs::copy(src.join(from), d).unwrap();
        }
        dir
    }

    #[test]
    fn real_excerpt_classes_and_water() {
        let dir = fixture_dir();
        let t = Terrain::load_dir(&dir, None).unwrap();
        let mut pts = Vec::new();
        for i in 0..80 {
            for j in 0..120 {
                pts.push(LatLon::new(
                    50.420_125 + i as f64 * 0.00025,
                    30.220_125 + j as f64 * 0.00025,
                ));
            }
        }
        let cells = t.cells(&pts).unwrap();
        let p = OffroadPolicy::default();
        let mut counts = std::collections::BTreeMap::new();
        let (mut blocked, mut cond, mut flood) = (0, 0, 0);
        for c in &cells {
            *counts.entry(c.class.unwrap()).or_insert(0usize) += 1;
            if c.water.flood_prone(p.flood_occurrence_pct) {
                flood += 1;
            }
            match p.passability(c) {
                Passability::Blocked(_) => blocked += 1,
                Passability::Conditional { .. } => cond += 1,
            }
            // ліс і вода ніколи не «умовно проїзні»
            if matches!(c.class, Some(LandClass::Tree | LandClass::Water)) {
                assert!(matches!(p.passability(c), Passability::Blocked(_)));
            }
        }
        assert!(counts[&LandClass::Tree] > counts[&LandClass::Crop]);
        assert!(counts.contains_key(&LandClass::Wetland));
        assert!(flood > 50, "заплава Ірпеня: {flood}");
        assert!(blocked > 1000 && cond > 1000, "{blocked} / {cond}");
        assert_eq!(t.attribution().len(), 2);
        assert!(t.describe()[0].contains("worldcover"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn policy_rules() {
        let p = OffroadPolicy::default();
        let cell = |class, occ, months, ndmi| TerrainCell {
            class: Some(class),
            water: WaterInfo {
                occurrence_pct: occ,
                months,
            },
            ndmi,
            change: None,
        };
        assert!(matches!(
            p.passability(&cell(LandClass::Crop, Some(0), Some(0), None)),
            Passability::Conditional { .. }
        ));
        // поле в заплаві — ні
        assert!(matches!(
            p.passability(&cell(LandClass::Crop, Some(20), Some(2), None)),
            Passability::Blocked(_)
        ));
        // мокре поле дорожче втричі
        let dry = p
            .passability(&cell(LandClass::Grass, None, None, Some(0.1)))
            .cost()
            .unwrap();
        let wet = p.passability(&cell(LandClass::Grass, None, None, Some(0.5)));
        assert!((wet.cost().unwrap() - 3.0 * dry).abs() < 1e-9);
        assert!(matches!(
            p.passability(&TerrainCell::default()),
            Passability::Blocked(_)
        ));
        // луки, де свіжий знімок показав знищену рослинність, — непроїзно, з датою знімка
        let mut changed = cell(LandClass::Grass, None, None, None);
        changed.change = Some(ChangeInfo {
            kind: ChangeKind::VegetationLoss,
            before: "2021-08-15".into(),
            after: "2025-08-31".into(),
        });
        match p.passability(&changed) {
            Passability::Blocked(r) => assert!(
                r.contains("2025-08-31") && r.contains("могло змінитися"),
                "{r}"
            ),
            other => panic!("{other:?}"),
        }
        changed.change.as_mut().unwrap().kind = ChangeKind::Unchanged;
        assert!(matches!(
            p.passability(&changed),
            Passability::Conditional { .. }
        ));
        assert!(matches!(
            p.passability(&cell(LandClass::Wetland, None, None, None)),
            Passability::Blocked(_)
        ));
    }
}
