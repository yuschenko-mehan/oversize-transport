//! Офлайн-карти, що не залежать від GPS і мережі.
//!
//! * [`geojson`] — читання GeoJSON (експорт з OpenStreetMap через `osmium export`, QGIS, ogr2ogr).
//! * [`roads`] — дорожній граф з обмеженнями (висота, ширина, маса, мости, переїзди, ЛЕП).
//! * [`dem`] — цифрова модель рельєфу у форматі ESRI ASCII Grid (SRTM, Copernicus DEM після `gdal_translate -of AAIGrid`).

pub mod dem;
pub mod geojson;
pub mod roads;

pub use dem::Dem;
pub use geojson::{Feature, Geometry};
pub use roads::{Edge, RoadAttrs, RoadNetwork};
