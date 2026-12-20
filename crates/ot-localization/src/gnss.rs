//! Охоронець GNSS: вирішує, чи можна довіряти черговому фіксу.

use crate::ekf::Ekf;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct GnssFix {
    pub t: f64,
    /// Координати в тій самій локальній системі, що й фільтр (м).
    pub x: f64,
    pub y: f64,
    pub hdop: f64,
    pub satellites: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum GnssTrust {
    /// Фікс узгоджений з власними датчиками — використовується.
    Trusted,
    /// Фікс поганої якості (мало супутників, великий HDOP) — ознака глушіння.
    DegradedJamming,
    /// Фікс суперечить одометрії/лідару — відкинуто.
    Rejected,
    /// Кілька фіксів поспіль узгоджено зсунуті — ймовірна підміна (спуфінг).
    SpoofingSuspected,
}

impl GnssTrust {
    pub fn label_uk(&self) -> &'static str {
        match self {
            GnssTrust::Trusted => "GNSS узгоджений, використано",
            GnssTrust::DegradedJamming => "GNSS погіршений — ознаки глушіння (РЕБ)",
            GnssTrust::Rejected => "GNSS суперечить власним датчикам — відкинуто",
            GnssTrust::SpoofingSuspected => "ймовірна підміна GNSS (спуфінг) — ігнорується",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct GnssGuard {
    /// Поріг χ² для 2 ступенів свободи (11.8 ≈ 99.7%).
    pub gate_chi2: f64,
    pub max_hdop: f64,
    pub min_satellites: u8,
    /// Після скількох відкинутих поспіль оголошувати підміну.
    pub spoof_after: u32,
    /// Найбільша фізично можлива швидкість поїзда, м/с.
    pub max_speed_mps: f64,
    /// Запас на похибку масштабу коліс, якої фільтр не моделює (м): без нього на довгій
    /// дорозі чесний GNSS час від часу виходить за поріг і помилково вважається підміною.
    pub odometry_bias_allowance_m: f64,
    consecutive_rejects: u32,
    last_fix: Option<GnssFix>,
    pub spoofing_active: bool,
    /// Після виявленої підміни GNSS знову приймається лише тоді, коли положення щойно
    /// підтверджене незалежно (лідар чи рельєф). Без цього повільна підміна з часом
    /// «влазить» у зону довіри, бо похибка одометрії росте.
    pub require_independent_after_spoof: bool,
    spoof_seen: bool,
}

impl Default for GnssGuard {
    fn default() -> Self {
        Self {
            gate_chi2: 11.8,
            max_hdop: 5.0,
            min_satellites: 5,
            spoof_after: 3,
            max_speed_mps: 25.0,
            odometry_bias_allowance_m: 3.0,
            consecutive_rejects: 0,
            last_fix: None,
            spoofing_active: false,
            require_independent_after_spoof: true,
            spoof_seen: false,
        }
    }
}

impl GnssGuard {
    /// Дисперсія вимірювання з HDOP (σ ≈ 2.5 м × HDOP).
    pub fn variance(fix: &GnssFix) -> f64 {
        (2.5 * fix.hdop.max(0.5)).powi(2)
    }

    pub fn check(&mut self, ekf: &Ekf, fix: &GnssFix) -> GnssTrust {
        self.check_anchored(ekf, fix, true)
    }

    /// `anchored` — чи підтверджене зараз положення незалежним джерелом (лідар, рельєф).
    pub fn check_anchored(&mut self, ekf: &Ekf, fix: &GnssFix, anchored: bool) -> GnssTrust {
        let jump = self.last_fix.is_some_and(|l| {
            let dt = (fix.t - l.t).max(1e-3);
            ((fix.x - l.x).powi(2) + (fix.y - l.y).powi(2)).sqrt() / dt > self.max_speed_mps * 1.5
        });
        self.last_fix = Some(*fix);
        if fix.satellites < self.min_satellites || fix.hdop > self.max_hdop {
            return GnssTrust::DegradedJamming;
        }
        let d2 = ekf.mahalanobis_xy(
            (fix.x, fix.y),
            Self::variance(fix) + self.odometry_bias_allowance_m.powi(2),
        );
        if d2 <= self.gate_chi2 && !jump && !self.spoofing_active {
            self.consecutive_rejects = 0;
            return GnssTrust::Trusted;
        }
        if self.spoof_seen && self.require_independent_after_spoof && !anchored {
            // після підміни без незалежного підтвердження GNSS не приймається взагалі
            self.spoofing_active = true;
            return GnssTrust::SpoofingSuspected;
        }
        if self.spoofing_active && d2 <= self.gate_chi2 {
            // підміна вважається завершеною лише після кількох узгоджених фіксів
            self.consecutive_rejects = self.consecutive_rejects.saturating_sub(1);
            if self.consecutive_rejects == 0 {
                self.spoofing_active = false;
                return GnssTrust::Trusted;
            }
            return GnssTrust::SpoofingSuspected;
        }
        self.consecutive_rejects += 1;
        if self.consecutive_rejects >= self.spoof_after {
            self.spoofing_active = true;
            self.spoof_seen = true;
            self.consecutive_rejects = self.consecutive_rejects.min(self.spoof_after);
            return GnssTrust::SpoofingSuspected;
        }
        GnssTrust::Rejected
    }
}
