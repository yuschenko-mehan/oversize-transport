//! Точка під'єднання нейромереж (ШІ) з робочим запасним геометричним методом.

use crate::cloud::PointCloud;
use crate::ground::GroundModel;
use ot_core::{Error, Result};
use serde::Serialize;

/// Будь-який рушій виводу: ONNX Runtime (крейт `ort`), TensorRT, віддалений сервер тощо.
/// Вхід і вихід — плоскі масиви f32 з формою.
pub trait InferenceBackend {
    fn name(&self) -> &str;
    fn infer(&self, input: &[f32], shape: &[usize]) -> Result<Vec<f32>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum SemanticLabel {
    Ground,
    LowVegetation,
    Tree,
    Object,
    Overhead,
    Unknown,
}

pub const MODEL_LABELS: [SemanticLabel; 6] = [
    SemanticLabel::Ground,
    SemanticLabel::LowVegetation,
    SemanticLabel::Tree,
    SemanticLabel::Object,
    SemanticLabel::Overhead,
    SemanticLabel::Unknown,
];

pub trait PointSegmenter {
    fn name(&self) -> String;
    fn segment(&self, cloud: &PointCloud, gm: &GroundModel) -> Result<Vec<SemanticLabel>>;
}

/// Геометричний поділ за висотою над землею — без моделі.
#[derive(Clone, Debug, Default)]
pub struct GeometricSegmenter;

impl PointSegmenter for GeometricSegmenter {
    fn name(&self) -> String {
        "геометричний".into()
    }
    fn segment(&self, cloud: &PointCloud, gm: &GroundModel) -> Result<Vec<SemanticLabel>> {
        // найнижча не-земляна точка в клітинці відрізняє навислі об'єкти від стоячих
        let mut lowest = gm.height.like(f64::MAX);
        let mut highest = gm.height.like(0.0f64);
        let hags: Vec<Option<f64>> = cloud.points.iter().map(|p| gm.hag(p.x, p.y, p.z)).collect();
        for (p, h) in cloud.points.iter().zip(&hags) {
            if let (Some(h), Some((i, j))) = (h, gm.height.index_of(p.x, p.y)) {
                if *h > gm.nonground_threshold(p.x, p.y) {
                    let l = lowest.get_mut(i, j);
                    *l = l.min(*h);
                    let t = highest.get_mut(i, j);
                    *t = t.max(*h);
                }
            }
        }
        Ok(cloud
            .points
            .iter()
            .zip(hags)
            .map(|(p, h)| {
                let Some(h) = h else {
                    return SemanticLabel::Unknown;
                };
                let Some((i, j)) = gm.height.index_of(p.x, p.y) else {
                    return SemanticLabel::Unknown;
                };
                if h <= gm.nonground_threshold(p.x, p.y) {
                    SemanticLabel::Ground
                } else if *lowest.get(i, j) >= 2.0 {
                    SemanticLabel::Overhead
                } else if *highest.get(i, j) >= 3.0 {
                    SemanticLabel::Tree
                } else if h < 0.8 && *highest.get(i, j) < 1.0 {
                    SemanticLabel::LowVegetation
                } else {
                    SemanticLabel::Object
                }
            })
            .collect())
    }
}

/// Сегментація моделлю. Ознаки точки: [x-cx, y-cy, висота над землею, інтенсивність/255].
/// Вихід моделі: [N, 6] оцінок класів у порядку [`MODEL_LABELS`].
pub struct ModelPointSegmenter<B: InferenceBackend> {
    pub backend: B,
}

impl<B: InferenceBackend> PointSegmenter for ModelPointSegmenter<B> {
    fn name(&self) -> String {
        format!("модель: {}", self.backend.name())
    }
    fn segment(&self, cloud: &PointCloud, gm: &GroundModel) -> Result<Vec<SemanticLabel>> {
        let (x0, y0, x1, y1) = cloud
            .bounds_xy()
            .ok_or_else(|| Error::invalid("порожня хмара"))?;
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let mut input = Vec::with_capacity(cloud.len() * 4);
        for p in &cloud.points {
            input.extend_from_slice(&[
                (p.x - cx) as f32,
                (p.y - cy) as f32,
                gm.hag(p.x, p.y, p.z).unwrap_or(0.0) as f32,
                p.intensity / 255.0,
            ]);
        }
        let out = self.backend.infer(&input, &[cloud.len(), 4])?;
        let k = MODEL_LABELS.len();
        if out.len() != cloud.len() * k {
            return Err(Error::invalid(format!(
                "модель повернула {} значень замість {}",
                out.len(),
                cloud.len() * k
            )));
        }
        Ok(out
            .chunks(k)
            .map(|s| {
                let best = (0..k)
                    .max_by(|&a, &b| s[a].total_cmp(&s[b]))
                    .unwrap_or(k - 1);
                MODEL_LABELS[best]
            })
            .collect())
    }
}

/// Спершу основний метод (модель), при помилці — запасний (геометричний).
pub struct SegmenterWithFallback<P: PointSegmenter, F: PointSegmenter> {
    pub primary: P,
    pub fallback: F,
}

#[derive(Debug)]
pub struct SegmentationOutcome {
    pub labels: Vec<SemanticLabel>,
    pub used: String,
    pub warning: Option<String>,
}

impl<P: PointSegmenter, F: PointSegmenter> SegmenterWithFallback<P, F> {
    pub fn run(&self, cloud: &PointCloud, gm: &GroundModel) -> Result<SegmentationOutcome> {
        match self.primary.segment(cloud, gm) {
            Ok(labels) => Ok(SegmentationOutcome {
                labels,
                used: self.primary.name(),
                warning: None,
            }),
            Err(e) => Ok(SegmentationOutcome {
                labels: self.fallback.segment(cloud, gm)?,
                used: self.fallback.name(),
                warning: Some(format!(
                    "{} не спрацював ({e}), використано {}",
                    self.primary.name(),
                    self.fallback.name()
                )),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::GroundParams;
    use crate::synthetic::{demo_scene, SceneLayout};

    struct Broken;
    impl InferenceBackend for Broken {
        fn name(&self) -> &str {
            "немає моделі"
        }
        fn infer(&self, _: &[f32], _: &[usize]) -> Result<Vec<f32>> {
            Err(Error::Unavailable("файл моделі не знайдено".into()))
        }
    }

    struct EverythingGround;
    impl InferenceBackend for EverythingGround {
        fn name(&self) -> &str {
            "фейкова"
        }
        fn infer(&self, _: &[f32], shape: &[usize]) -> Result<Vec<f32>> {
            Ok((0..shape[0])
                .flat_map(|_| [1.0, 0.0, 0.0, 0.0, 0.0, 0.0])
                .collect())
        }
    }

    #[test]
    fn geometric_labels_and_fallback() {
        let cloud = demo_scene(&SceneLayout::default(), 3);
        let gm = GroundModel::estimate(&cloud, GroundParams::default()).unwrap();
        let geo = GeometricSegmenter.segment(&cloud, &gm).unwrap();
        assert!(geo.contains(&SemanticLabel::Overhead));
        assert!(geo.contains(&SemanticLabel::Tree));
        let s = SegmenterWithFallback {
            primary: ModelPointSegmenter { backend: Broken },
            fallback: GeometricSegmenter,
        };
        let out = s.run(&cloud, &gm).unwrap();
        assert!(out.warning.is_some());
        assert_eq!(out.labels.len(), cloud.len());
        let ok = SegmenterWithFallback {
            primary: ModelPointSegmenter {
                backend: EverythingGround,
            },
            fallback: GeometricSegmenter,
        };
        let out = ok.run(&cloud, &gm).unwrap();
        assert!(out.warning.is_none() && out.labels.iter().all(|l| *l == SemanticLabel::Ground));
    }
}
