//! Офлайн-карти, що не залежать від GPS і мережі.
//!
//! * [`geojson`] — читання GeoJSON (власний імпорт OpenStreetMap, QGIS, ogr2ogr).
//! * [`osm`] — імпорт OpenStreetMap (`.osm.pbf`, `.osm`) в офлайн-формат системи з атрибутами для негабариту.
//! * [`roads`] — дорожній граф з обмеженнями (висота, ширина, маса, мости, переїзди, ЛЕП).
//! * [`rail`], [`water`], [`terminals`] — залізниця, водні шляхи й точки перевантаження; [`osm_modes`] — їх імпорт з OSM.
//! * [`overhead`] — перешкоди над шляхом (ЛЕП, контактна мережа, кабелі, протидронові сітки, гілки, мости).
//! * [`dem`] — рельєф: ESRI ASCII Grid і GeoTIFF (Copernicus DEM GLO-30, SRTM), набір тайлів [`DemSet`].
//! * [`raster`] — великі растри, що читаються плитками на вимогу.
//! * [`terrain`] — місцевість поза дорогою: покрив землі ESA WorldCover, вода JRC, вологість Sentinel-2, рови й насипи з OSM.
//! * [`attribution`] — ліцензійні вимоги OpenStreetMap (ODbL), Copernicus DEM, ESA WorldCover, JRC.

pub mod attribution;
pub mod bbox;
pub mod changes;
pub mod dem;
pub mod geojson;
pub mod geotiff;
pub mod graph;
pub mod osm;
pub mod osm_modes;
pub mod overhead;
pub mod rail;
pub mod raster;
pub mod roads;
pub mod terminals;
pub mod terrain;
pub mod utm;
pub mod water;

pub use bbox::BBox;
pub use dem::{Dem, DemSet, ElevationModel};
pub use geojson::{Feature, Geometry};
pub use graph::{Graph, GraphEdge, HasOverhead, LineAttrs};
pub use overhead::{OverheadItem, OverheadKind};
pub use rail::{RailAttrs, RailNetwork};
pub use roads::{Edge, RoadAttrs, RoadNetwork};
pub use terminals::{Equipment, EquipmentKind, Mode, Terminal};
pub use terrain::{LandClass, OffroadPolicy, Passability, Terrain, TerrainCell};
pub use water::{WaterAttrs, WaterNetwork};
