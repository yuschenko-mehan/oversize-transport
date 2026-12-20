//! Визначення положення, стійке до РЕБ (глушіння й підміни GPS/GNSS).
//!
//! Основа — власні датчики машини, яких не можна заглушити ззовні:
//! * одометрія коліс + гіроскоп (IMU) — [`ekf::Ekf::predict`];
//! * звірка скану лідара з офлайн-картою орієнтирів — [`icp::Icp2d`];
//! * звірка профілю висот з цифровою моделлю рельєфу — [`terrain::TerrainMatcher`].
//!
//! [`route_sim`] перевіряє все це вздовж справжнього маршруту з карти OpenStreetMap і рельєфу Copernicus.
//!
//! GNSS — лише необов'язкове джерело, якому не довіряють наосліп: [`gnss::GnssGuard`]
//! відкидає стрибки, неможливі швидкості й узгоджені зсуви, характерні для підміни (спуфінгу).
//! Кілька систем (GPS, ГЛОНАСС, Galileo, BeiDou) звіряються ще й між собою ([`gnss::GnssGuard::check_multi`]),
//! рядки приймача читає [`nmea`].
//! Ще одне джерело — «сигнали нагоди» ([`rf`]): Wi-Fi, вишки мобільного зв'язку, радіостанції.

pub mod ekf;
pub mod gnss;
pub mod icp;
pub mod localizer;
pub mod nmea;
pub mod rf;
pub mod route_sim;
pub mod sim;
pub mod terrain;

pub use ekf::{Ekf, Pose2};
pub use gnss::{Constellation, ConstellationFix, GnssFix, GnssGuard, GnssTrust, MultiCheck};
pub use icp::{Icp2d, ScanMatch};
pub use localizer::{Localizer, LocalizerStatus, PositionSource};
pub use terrain::{HeightMap, TerrainMatcher};

/// Нормалізація кута в [-π, π).
pub fn wrap_angle(a: f64) -> f64 {
    let mut a = (a + std::f64::consts::PI) % (2.0 * std::f64::consts::PI);
    if a < 0.0 {
        a += 2.0 * std::f64::consts::PI;
    }
    a - std::f64::consts::PI
}
