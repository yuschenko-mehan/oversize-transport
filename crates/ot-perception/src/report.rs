//! Зведений звіт про місцевість зрозумілою мовою.

use crate::camera::FrameAnalysis;
use crate::cloud::PointCloud;
use crate::corridor::{analyze_corridor, ClearanceReport, Envelope};
use crate::features::{
    detect_obstacles, detect_relief_features, Obstacle, ObstacleKind, ReliefFeature, ReliefKind,
    ReliefParams,
};
use crate::ground::{GroundModel, GroundParams};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Severity {
    Info,
    Caution,
    Stop,
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub severity: Severity,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TerrainReport {
    pub points: usize,
    pub relief: Vec<ReliefFeature>,
    pub obstacles: Vec<Obstacle>,
    pub corridor: Option<ClearanceReport>,
    pub camera: Option<FrameAnalysis>,
    pub findings: Vec<Finding>,
}

pub const MINE_NOTE: &str = "Лідар і камера не виявляють мін. Насипи, окопи, лісосмуги й узбіччя в районах бойових дій вважайте потенційно замінованими.";

/// Повний аналіз: земля → рельєф → перешкоди → коридор (якщо задано шлях) → камера.
pub fn analyze_terrain(
    cloud: &PointCloud,
    path: Option<(&[(f64, f64)], &Envelope)>,
    camera: Option<FrameAnalysis>,
) -> Option<TerrainReport> {
    let gm = GroundModel::estimate(cloud, GroundParams::default())?;
    let relief = detect_relief_features(&gm, ReliefParams::default());
    let obstacles = detect_obstacles(cloud, &gm);
    let corridor = path.map(|(p, e)| analyze_corridor(cloud, &gm, p, e));
    let mut findings = Vec::new();
    for r in &relief {
        let text = match r.kind {
            ReliefKind::Embankment => format!(
                "насип/вал: висота {:.1} м, довжина {:.0} м, центр ({:.0}; {:.0})",
                r.magnitude_m, r.length_m, r.center.0, r.center.1
            ),
            ReliefKind::Trench => format!(
                "окоп/рів: глибина {:.1} м, довжина {:.0} м, центр ({:.0}; {:.0})",
                r.magnitude_m, r.length_m, r.center.0, r.center.1
            ),
        };
        findings.push(Finding {
            severity: Severity::Caution,
            text,
        });
    }
    for o in &obstacles {
        let (sev, text) = match o.kind {
            ObstacleKind::Forest => (
                Severity::Info,
                format!("ліс/лісосмуга: висота до {:.0} м", o.max_height_m),
            ),
            ObstacleKind::Tree => (
                Severity::Info,
                format!("дерево: висота {:.0} м", o.max_height_m),
            ),
            ObstacleKind::Object => (
                Severity::Caution,
                format!(
                    "предмет на землі висотою {:.1} м біля ({:.0}; {:.0})",
                    o.max_height_m, o.center.0, o.center.1
                ),
            ),
            ObstacleKind::Overhead => (
                Severity::Caution,
                format!(
                    "над землею навислий об'єкт (дріт/гілки/проліт), найнижча точка {:.2} м",
                    o.min_height_m
                ),
            ),
        };
        findings.push(Finding {
            severity: sev,
            text,
        });
    }
    if let Some(c) = &corridor {
        for i in &c.issues {
            findings.push(Finding {
                severity: Severity::Stop,
                text: format!("{:.0} м від початку: {}", i.station_m, i.description),
            });
        }
    }
    if let Some(cam) = &camera {
        for n in &cam.notes {
            findings.push(Finding {
                severity: Severity::Info,
                text: format!("камера: {n}"),
            });
        }
    }
    if !relief.is_empty() || obstacles.iter().any(|o| o.kind == ObstacleKind::Forest) {
        findings.push(Finding {
            severity: Severity::Caution,
            text: MINE_NOTE.into(),
        });
    }
    findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
    Some(TerrainReport {
        points: cloud.len(),
        relief,
        obstacles,
        corridor,
        camera,
        findings,
    })
}
