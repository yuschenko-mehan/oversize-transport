//! Зір: що видно на кадрі камери. Модель зору → структурований опис; без моделі — класичний аналіз.

use crate::llm::{extract_json, VisionModel};
use crate::png::encode_rgb;
use ot_core::Result;
use ot_perception::camera::{ClassicFrameAnalyzer, FrameAnalyzer, RgbImage};
use serde::{Deserialize, Serialize};

/// Що видно на кадрі. Невідоме — `None`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SceneObservation {
    pub road_visible: Option<bool>,
    pub forest: Option<bool>,
    pub water: Option<bool>,
    pub embankment: Option<bool>,
    pub trench: Option<bool>,
    pub bridge_or_overpass: Option<bool>,
    pub power_lines: Option<bool>,
    pub obstacle_on_road: Option<bool>,
    /// Знак обмеження висоти, якщо його видно (м).
    pub height_sign_m: Option<f64>,
    #[serde(default)]
    pub notes: String,
    /// Хто зробив висновок.
    #[serde(default)]
    pub source: String,
}

pub const ZIR_PROMPT: &str = r#"Ти аналізуєш кадр з камери великогабаритного автопоїзда на дорозі.
Поверни лише JSON з полями (true/false/null, якщо не впевнений):
{"road_visible":..., "forest":..., "water":..., "embankment":..., "trench":..., "bridge_or_overpass":...,
 "power_lines":..., "obstacle_on_road":..., "height_sign_m": число або null, "notes": "коротко українською"}
Не вигадуй: якщо не видно — null. Не роби висновків про наявність чи відсутність мін."#;

pub struct Zir<V: VisionModel> {
    pub model: Option<V>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ZirResult {
    pub observation: SceneObservation,
    /// Пояснення, якщо модель недоступна і використано запасний метод.
    pub fallback_reason: Option<String>,
}

impl<V: VisionModel> Zir<V> {
    pub fn observe(&self, img: &RgbImage) -> Result<ZirResult> {
        if let Some(m) = &self.model {
            match m.describe(&encode_rgb(img), ZIR_PROMPT) {
                Ok(text) => {
                    if let Some(v) = extract_json(&text) {
                        if let Ok(mut obs) = serde_json::from_value::<SceneObservation>(v) {
                            obs.source = m.name();
                            return Ok(ZirResult {
                                observation: obs,
                                fallback_reason: None,
                            });
                        }
                    }
                    return Ok(ZirResult {
                        observation: classic(img)?,
                        fallback_reason: Some(format!("{} повернула не JSON", m.name())),
                    });
                }
                Err(e) => {
                    return Ok(ZirResult {
                        observation: classic(img)?,
                        fallback_reason: Some(e.to_string()),
                    })
                }
            }
        }
        Ok(ZirResult {
            observation: classic(img)?,
            fallback_reason: Some("модель зору не налаштована".into()),
        })
    }
}

/// Перетворення класичного аналізу кадру в той самий формат спостереження.
pub fn classic(img: &RgbImage) -> Result<SceneObservation> {
    let a = ClassicFrameAnalyzer.analyze(img)?;
    Ok(SceneObservation {
        road_visible: Some(a.road_ahead),
        forest: Some(a.vegetation_fraction > 0.35),
        water: None,
        embankment: (a.bare_soil_fraction > 0.15).then_some(true),
        trench: None,
        bridge_or_overpass: None,
        power_lines: None,
        obstacle_on_road: None,
        height_sign_m: None,
        notes: a.notes.join("; "),
        source: a.analyzer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ot_core::Error;
    use ot_perception::camera::synthetic_frame;

    struct FakeVision(&'static str);
    impl VisionModel for FakeVision {
        fn name(&self) -> String {
            "фейкова модель".into()
        }
        fn describe(&self, png: &[u8], _p: &str) -> Result<String> {
            assert_eq!(&png[1..4], b"PNG");
            Ok(self.0.to_string())
        }
    }
    struct Offline;
    impl VisionModel for Offline {
        fn name(&self) -> String {
            "offline".into()
        }
        fn describe(&self, _: &[u8], _: &str) -> Result<String> {
            Err(Error::Unavailable("Ollama не запущено".into()))
        }
    }

    #[test]
    fn model_json_and_fallbacks() {
        let img = synthetic_frame(64, 48);
        let z = Zir { model: Some(FakeVision("```json\n{\"road_visible\":true,\"bridge_or_overpass\":true,\"height_sign_m\":4.5,\"notes\":\"шляхопровід\"}\n```")) };
        let r = z.observe(&img).unwrap();
        assert_eq!(r.observation.height_sign_m, Some(4.5));
        assert!(r.fallback_reason.is_none());
        let r = Zir {
            model: Some(Offline),
        }
        .observe(&img)
        .unwrap();
        assert!(r.fallback_reason.unwrap().contains("Ollama"));
        assert_eq!(r.observation.road_visible, Some(true));
        let r = Zir {
            model: Some(FakeVision("не знаю")),
        }
        .observe(&img)
        .unwrap();
        assert!(r.fallback_reason.is_some());
    }
}
