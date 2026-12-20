//! Злиття всіх джерел положення.

use crate::ekf::{Ekf, Pose2};
use crate::gnss::{ConstellationFix, GnssFix, GnssGuard, GnssTrust, MultiCheck};
use crate::icp::Icp2d;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum PositionSource {
    Odometry,
    Lidar,
    Gnss,
    Terrain,
    /// Wi-Fi, вишки мобільного зв'язку, радіостанції.
    Radio,
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalizerStatus {
    pub pose: Pose2,
    pub sigma_m: f64,
    pub last_fix_source: Option<PositionSource>,
    pub seconds_since_absolute_fix: f64,
    pub gnss: Option<GnssTrust>,
    pub mode: String,
}

pub struct Localizer {
    pub ekf: Ekf,
    pub guard: GnssGuard,
    pub icp: Option<Icp2d>,
    pub use_gnss: bool,
    t: f64,
    last_abs_fix_t: f64,
    /// Остання незалежна від GNSS абсолютна поправка (лідар, рельєф).
    last_independent_t: f64,
    last_source: Option<PositionSource>,
    last_gnss: Option<GnssTrust>,
    last_outliers: Vec<crate::gnss::Constellation>,
    last_radio_ok: bool,
    /// Наскільки можуть розходитися незалежні супутникові системи, щоб вважатися згодними, м.
    pub constellation_agree_m: f64,
    pub events: Vec<String>,
}

impl Localizer {
    pub fn new(start: Pose2, icp: Option<Icp2d>) -> Self {
        Self {
            ekf: Ekf::new(start, 2.0, 0.02),
            guard: GnssGuard::default(),
            icp,
            use_gnss: true,
            t: 0.0,
            last_abs_fix_t: 0.0,
            last_independent_t: f64::NEG_INFINITY,
            last_source: None,
            last_gnss: None,
            last_outliers: Vec::new(),
            last_radio_ok: true,
            constellation_agree_m: 15.0,
            events: Vec::new(),
        }
    }

    pub fn odometry(&mut self, v: f64, w: f64, dt: f64) {
        self.ekf.predict(v, w, dt);
        self.t += dt;
    }

    pub fn gnss(&mut self, fix: &GnssFix) -> GnssTrust {
        if !self.use_gnss {
            return GnssTrust::Rejected;
        }
        let anchored = self.t - self.last_independent_t < 30.0;
        let trust = self.guard.check_anchored(&self.ekf, fix, anchored);
        if trust == GnssTrust::Trusted {
            self.ekf.update_xy((fix.x, fix.y), GnssGuard::variance(fix));
            self.last_abs_fix_t = self.t;
            self.last_source = Some(PositionSource::Gnss);
        }
        if self.last_gnss != Some(trust) {
            self.events
                .push(format!("t={:.0} с: {}", self.t, trust.label_uk()));
        }
        self.last_gnss = Some(trust);
        trust
    }

    /// Кілька супутникових систем одночасно (GPS, ГЛОНАСС, Galileo, BeiDou…): кожна звіряється
    /// з іншими й з власними датчиками; підмінена система відкидається, решта використовується.
    pub fn gnss_multi(&mut self, fixes: &[ConstellationFix]) -> MultiCheck {
        if !self.use_gnss {
            return MultiCheck {
                accepted: None,
                trust: GnssTrust::Rejected,
                agreeing: Vec::new(),
                outliers: Vec::new(),
                degraded: Vec::new(),
            };
        }
        let anchored = self.t - self.last_independent_t < 30.0;
        let r = self
            .guard
            .check_multi(&self.ekf, fixes, anchored, self.constellation_agree_m);
        if let Some(f) = &r.accepted {
            self.ekf.update_xy((f.x, f.y), GnssGuard::variance(f));
            self.last_abs_fix_t = self.t;
            self.last_source = Some(PositionSource::Gnss);
        }
        if r.outliers != self.last_outliers {
            if !r.outliers.is_empty() {
                let names: Vec<&str> = r.outliers.iter().map(|c| c.label()).collect();
                self.events.push(format!(
                    "t={:.0} с: {} розходиться з іншими системами — ймовірна підміна, відкинуто",
                    self.t,
                    names.join(", ")
                ));
            } else {
                self.events.push(format!(
                    "t={:.0} с: усі супутникові системи знову узгоджені",
                    self.t
                ));
            }
            self.last_outliers = r.outliers.clone();
        }
        if self.last_gnss != Some(r.trust) {
            self.events
                .push(format!("t={:.0} с: {}", self.t, r.trust.label_uk()));
        }
        self.last_gnss = Some(r.trust);
        r
    }

    /// Звірка скану з картою; повертає true, якщо положення уточнено.
    pub fn lidar_scan(&mut self, scan: &[(f64, f64)]) -> bool {
        let Some(icp) = &self.icp else { return false };
        let Some(m) = icp.match_scan(scan, self.ekf.pose) else {
            return false;
        };
        if m.inlier_ratio < 0.6 || m.rms_m > 1.0 {
            return false;
        }
        // захист від хибної звірки: стрибок не більший за 5σ
        if m.pose.dist(&self.ekf.pose) > 5.0 * self.ekf.sigma_xy().max(1.0) {
            self.events.push(format!(
                "t={:.0} с: звірку лідара відкинуто як неправдоподібну",
                self.t
            ));
            return false;
        }
        let r = (m.rms_m.max(0.1) * 1.5).powi(2);
        self.ekf.update_pose(m.pose, r, 0.01f64.powi(2));
        self.last_abs_fix_t = self.t;
        self.last_independent_t = self.t;
        self.last_source = Some(PositionSource::Lidar);
        true
    }

    /// Положення за радіосигналами. Проходить перевірку на узгодженість (фальшиві вишки, перенесені
    /// точки доступу) і не вважається незалежним підтвердженням після підміни GNSS. Поправку дають
    /// лише передавачі з відомою моделлю відстані; самі зони чутності вишок лише звіряються.
    pub fn radio_fix(&mut self, f: &crate::rf::RfFix) -> bool {
        let r = f.sigma_m * f.sigma_m;
        if self.ekf.mahalanobis_xy((f.x, f.y), r) > 11.8 {
            if self.last_radio_ok {
                self.events.push(format!(
                    "t={:.0} с: положення за радіосигналами суперечить іншим датчикам — відкинуто",
                    self.t
                ));
            }
            self.last_radio_ok = false;
            return false;
        }
        self.last_radio_ok = true;
        if f.ranged == 0 {
            // лише зони чутності вишок: центр зони — не положення машини, а зсунута оцінка, тож
            // вона тільки перевіряє на грубі помилки й не тягне фільтр
            return true;
        }
        self.ekf.update_xy((f.x, f.y), r);
        if self.t - self.last_abs_fix_t > 2.0 {
            self.last_source = Some(PositionSource::Radio);
        }
        true
    }

    pub fn terrain_fix(&mut self, x: f64, y: f64, sigma_m: f64) {
        self.ekf.update_xy((x, y), sigma_m * sigma_m);
        self.last_abs_fix_t = self.t;
        self.last_independent_t = self.t;
        self.last_source = Some(PositionSource::Terrain);
    }

    pub fn status(&self) -> LocalizerStatus {
        let since = self.t - self.last_abs_fix_t;
        let mode = match self.last_source {
            Some(PositionSource::Lidar) if since < 10.0 => "лідар + карта орієнтирів (без GPS)",
            Some(PositionSource::Gnss) if since < 10.0 => "GNSS, перевірений власними датчиками",
            Some(PositionSource::Terrain) if since < 30.0 => "звірка з рельєфом (без GPS)",
            Some(PositionSource::Radio) => {
                "одометрія + радіосигнали (Wi-Fi, вишки) — точність десятки метрів"
            }
            _ => "лише одометрія — похибка зростає",
        };
        LocalizerStatus {
            pose: self.ekf.pose,
            sigma_m: self.ekf.sigma_xy(),
            last_fix_source: self.last_source,
            seconds_since_absolute_fix: since,
            gnss: self.last_gnss,
            mode: mode.into(),
        }
    }
}
