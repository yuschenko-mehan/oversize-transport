//! Базові типи системи великогабаритних перевезень.
//!
//! Усі розрахунки ведуться в метричних одиницях (метри, тонни, градуси).
//! Перетворення в імперські одиниці — лише для показу (див. [`units`]).

pub mod error;
pub mod geo;
pub mod i18n;
pub mod shipment;
pub mod units;

pub use error::{Error, Result};
pub use geo::{LatLon, LocalFrame};
pub use i18n::Lang;
pub use shipment::{Axle, AxleGroup, Cargo, CargoKind, Convoy, Party, Shipment};
pub use units::Units;
