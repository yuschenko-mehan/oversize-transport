//! Сприйняття: хмара точок лідара і кадри камер.
//!
//! Усе працює без нейромережі (класичні геометричні методи). Нейромережу можна
//! під'єднати через трейт [`infer::InferenceBackend`] (наприклад ONNX Runtime) —
//! тоді [`infer::ModelPointSegmenter`] використовує модель, а при помилці
//! [`infer::SegmenterWithFallback`] повертається до геометричного методу.
//!
//! **Міни.** Цей крейт не виявляє мін і не робить висновків про безпечність ділянки.
//! Насипи, окопи й лісосмуги лише позначаються як місця підвищеної уваги.

pub mod camera;
pub mod cloud;
pub mod corridor;
pub mod features;
pub mod grid;
pub mod ground;
pub mod infer;
pub mod report;
pub mod rng;
pub mod synthetic;

pub use cloud::{Point, PointCloud};
pub use corridor::{analyze_corridor, ClearanceReport, Envelope};
pub use features::{
    detect_obstacles, detect_relief_features, Obstacle, ObstacleKind, ReliefFeature, ReliefKind,
};
pub use ground::GroundModel;
pub use report::{analyze_terrain, Finding, Severity, TerrainReport};
