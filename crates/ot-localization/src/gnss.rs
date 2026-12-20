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

/// Супутникова система. Приймач, налаштований видавати окреме рішення для кожної системи
/// (або окремі рядки NMEA з різними позначками GP/GL/GA/GB), дає змогу звіряти їх між собою.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum Constellation {
    Gps,
    Glonass,
    Galileo,
    Beidou,
    Qzss,
    Navic,
    /// Спільне рішення приймача з кількох систем.
    Combined,
}

impl Constellation {
    pub fn label(&self) -> &'static str {
        match self {
            Constellation::Gps => "GPS",
            Constellation::Glonass => "ГЛОНАСС",
            Constellation::Galileo => "Galileo",
            Constellation::Beidou => "BeiDou",
            Constellation::Qzss => "QZSS",
            Constellation::Navic => "NavIC",
            Constellation::Combined => "GNSS (спільне рішення)",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ConstellationFix {
    pub system: Constellation,
    pub fix: GnssFix,
}

#[derive(Clone, Debug, Serialize)]
pub struct MultiCheck {
    /// Що пішло у фільтр (середнє узгоджених систем), якщо пішло.
    pub accepted: Option<GnssFix>,
    pub trust: GnssTrust,
    /// Системи, що погодилися між собою.
    pub agreeing: Vec<Constellation>,
    /// Системи, що розійшлися з рештою (ймовірна підміна саме їх).
    pub outliers: Vec<Constellation>,
    /// Системи з поганим сигналом (глушіння).
    pub degraded: Vec<Constellation>,
}

impl GnssGuard {
    /// Звірка кількох супутникових систем між собою й з власними датчиками.
    ///
    /// Підміна зазвичай б'є по одній системі (найчастіше GPS L1), а глушіння — по всіх. Тому:
    /// системи з поганим сигналом відкидаються; з решти шукається найбільша група, що погоджується
    /// між собою в межах `agree_m`; системи поза групою позначаються як підмінені й відкидаються
    /// одразу, без очікування, поки фільтр помітить розбіжність. Якщо підмінено всі системи
    /// узгоджено, спрацьовує звичайний захист і повторна довіра лише з лідаром чи рельєфом. Середнє групи проходить звичайну
    /// перевірку [`GnssGuard::check_anchored`]. Одна система — як раніше. Якщо групи немає
    /// (дві системи розходяться), довіри немає жодній.
    pub fn check_multi(
        &mut self,
        ekf: &Ekf,
        fixes: &[ConstellationFix],
        anchored: bool,
        agree_m: f64,
    ) -> MultiCheck {
        let (good, degraded): (Vec<&ConstellationFix>, Vec<&ConstellationFix>) =
            fixes.iter().partition(|f| {
                f.fix.satellites >= self.min_satellites.min(4) && f.fix.hdop <= self.max_hdop
            });
        let degraded: Vec<Constellation> = degraded.iter().map(|f| f.system).collect();
        let empty = |trust, outliers, degraded| MultiCheck {
            accepted: None,
            trust,
            agreeing: Vec::new(),
            outliers,
            degraded,
        };
        if good.is_empty() {
            return empty(GnssTrust::DegradedJamming, Vec::new(), degraded);
        }
        // найбільша група систем, що попарно близькі до свого «центру»
        let dist = |a: &GnssFix, b: &GnssFix| ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
        let mut best: Vec<usize> = Vec::new();
        for i in 0..good.len() {
            let group: Vec<usize> = (0..good.len())
                .filter(|&j| dist(&good[i].fix, &good[j].fix) <= agree_m)
                .collect();
            if group.len() > best.len() {
                best = group;
            }
        }
        if good.len() >= 2 && best.len() * 2 <= good.len() {
            // немає більшості (наприклад, дві системи розходяться) — не довіряємо жодній
            self.consecutive_rejects += 1;
            if self.consecutive_rejects >= self.spoof_after {
                self.spoofing_active = true;
                self.spoof_seen = true;
            }
            let all = good.iter().map(|f| f.system).collect();
            return empty(GnssTrust::SpoofingSuspected, all, degraded);
        }
        let outliers: Vec<Constellation> = (0..good.len())
            .filter(|j| !best.contains(j))
            .map(|j| good[j].system)
            .collect();
        let n = best.len() as f64;
        let mut f = good[best[0]].fix;
        f.x = best.iter().map(|&j| good[j].fix.x).sum::<f64>() / n;
        f.y = best.iter().map(|&j| good[j].fix.y).sum::<f64>() / n;
        f.hdop = best
            .iter()
            .map(|&j| good[j].fix.hdop)
            .fold(f64::INFINITY, f64::min);
        f.satellites = best
            .iter()
            .map(|&j| good[j].fix.satellites as u32)
            .sum::<u32>()
            .min(255) as u8;
        // дві й більше незалежні системи, що погоджуються, — теж підтвердження, але не після
        // узгодженої підміни всіх систем разом (тоді лише лідар чи рельєф)
        let anchor = anchored || (best.len() >= 2 && !self.spoof_seen);
        let trust = self.check_anchored(ekf, &f, anchor);
        MultiCheck {
            accepted: (trust == GnssTrust::Trusted).then_some(f),
            trust,
            agreeing: best.iter().map(|&j| good[j].system).collect(),
            outliers,
            degraded,
        }
    }
}

#[cfg(test)]
mod multi_tests {
    use super::*;
    use crate::ekf::Pose2;

    fn fix(system: Constellation, x: f64, y: f64, sats: u8) -> ConstellationFix {
        ConstellationFix {
            system,
            fix: GnssFix {
                t: 0.0,
                x,
                y,
                hdop: 0.9,
                satellites: sats,
            },
        }
    }

    #[test]
    fn spoofed_gps_outvoted_by_others() {
        let ekf = Ekf::new(Pose2::new(0.0, 0.0, 0.0), 2.0, 0.02);
        let mut g = GnssGuard::default();
        let r = g.check_multi(
            &ekf,
            &[
                fix(Constellation::Gps, 300.0, 150.0, 10),
                fix(Constellation::Glonass, 1.0, -1.0, 8),
                fix(Constellation::Galileo, -1.0, 1.0, 7),
            ],
            false,
            15.0,
        );
        assert_eq!(r.trust, GnssTrust::Trusted, "{r:?}");
        assert_eq!(r.outliers, vec![Constellation::Gps]);
        let a = r.accepted.unwrap();
        assert!(a.x.abs() < 2.0 && a.y.abs() < 2.0);
    }

    #[test]
    fn two_disagreeing_systems_are_not_trusted_and_jamming_detected() {
        let ekf = Ekf::new(Pose2::new(0.0, 0.0, 0.0), 2.0, 0.02);
        let mut g = GnssGuard::default();
        let r = g.check_multi(
            &ekf,
            &[
                fix(Constellation::Gps, 300.0, 0.0, 10),
                fix(Constellation::Glonass, 0.0, 0.0, 8),
            ],
            false,
            15.0,
        );
        assert!(r.accepted.is_none(), "{r:?}");
        let r = g.check_multi(
            &ekf,
            &[
                fix(Constellation::Gps, 0.0, 0.0, 2),
                fix(Constellation::Glonass, 0.0, 0.0, 1),
            ],
            false,
            15.0,
        );
        assert_eq!(r.trust, GnssTrust::DegradedJamming);
        assert_eq!(r.degraded.len(), 2);
    }
}
