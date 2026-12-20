//! Мультимодальні перевезення негабариту: дорога, залізниця, вода й перевантаження між ними.
//!
//! * [`rules`] — правила режимів (габарит навантаження, контактна мережа, запас під мостами, норми ЛЕП) з джерелами.
//! * [`vehicles`] — вагони й судна з паспортів і завантажений стан (верх вантажу над рейкою, осадка, висота над водою).
//! * [`overhead`] — перешкоди над шляхом на всіх ділянках: ЛЕП, контактна мережа, кабелі, протидронові сітки, гілки, мости.
//! * [`plan`] — пошук і порівняння варіантів за часом, невідомими й погодженнями; план дозволів для кожного.
//! * [`report`] — звіт Markdown і GeoJSON.
//!
//! Мінні зони з офіційних карт виключаються на всіх видах транспорту так само, як на дорогах.
//! Усі правила — чернетки для перевірки; швидкості й тривалості — припущення для порівняння.

pub mod overhead;
pub mod plan;
pub mod report;
pub mod rules;
pub mod vehicles;

pub use overhead::{OverheadAllowances, OverheadCheck, OverheadStatus};
pub use plan::{
    compare, Comparison, Leg, MultimodalInput, MultimodalOptions, Part, Transfer, TransportOption,
};
pub use rules::ModeRules;
pub use vehicles::{RailLoad, Vehicles, VesselType, WagonType, WaterLoad};
