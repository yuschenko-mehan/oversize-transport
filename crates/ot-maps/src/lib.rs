//! Офлайн-карти, що не залежать від GPS і мережі.
//!
//! * [`geojson`] — читання GeoJSON (власний імпорт OpenStreetMap, QGIS, ogr2ogr).
//! * [`osm`] — імпорт OpenStreetMap (`.osm.pbf`, `.osm`) в офлайн-формат системи з атрибутами для негабариту.
//! * [`roads`] — дорожній граф з обмеженнями (висота, ширина, маса, мости, переїзди, ЛЕП).
//! * [`dem`] — рельєф: ESRI ASCII Grid і GeoTIFF (Copernicus DEM GLO-30, SRTM), набір тайлів [`DemSet`].
//! * [`attribution`] — ліцензійні вимоги OpenStreetMap (ODbL) і Copernicus DEM.

pub mod attribution;
pub mod bbox;
pub mod dem;
pub mod geojson;
pub mod geotiff;
pub mod osm;
pub mod roads;

pub use bbox::BBox;
pub use dem::{Dem, DemSet, ElevationModel};
pub use geojson::{Feature, Geometry};
pub use roads::{Edge, RoadAttrs, RoadNetwork};
