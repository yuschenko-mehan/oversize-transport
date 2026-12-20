//! Ліцензійні вимоги до відкритих даних. Ці тексти йдуть у кожен файл, зроблений з цих даних,
//! і в звіти, щоб не порушити ліцензії.

/// Обов'язкова атрибуція OpenStreetMap (https://www.openstreetmap.org/copyright).
pub const OSM: &str = "© учасники OpenStreetMap (OpenStreetMap contributors), дані доступні за ліцензією Open Database License (ODbL) 1.0: https://www.openstreetmap.org/copyright";

/// Коротка атрибуція OSM для схем і підписів.
pub const OSM_SHORT: &str = "© OpenStreetMap contributors, ODbL";

/// Атрибуція Copernicus DEM GLO-30 (ліцензія ESA/Copernicus на DEM, безоплатно з обов'язковим зазначенням джерела).
pub const COPERNICUS_DEM: &str = "Copernicus DEM GLO-30: © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved";

pub const COPERNICUS_DEM_SHORT: &str = "Copernicus DEM GLO-30 (© DLR, © Airbus, ЄС/ESA)";

/// Текст файлу ATTRIBUTION.md поруч з імпортованими даними.
pub fn data_notice(osm_source: &str, dem_note: Option<&str>) -> String {
    let mut s = String::from("# Джерела й ліцензії даних\n\n");
    s.push_str("## Дороги, мости, ЛЕП, орієнтири\n\n");
    s.push_str(OSM);
    s.push_str("\n\n");
    s.push_str(&format!("Вихідний файл: `{osm_source}`.\n\n"));
    s.push_str(
        "Файли `roads.geojson` і `landmarks.geojson` — похідна база даних від OpenStreetMap, тому на них \
         теж поширюється ODbL 1.0: якщо передаєте їх іншим, передавайте з цим файлом і на тих самих умовах \
         (share-alike); у картах і схемах, зроблених з цих даних, зазначайте «© OpenStreetMap contributors».\n\n\
         Дані OpenStreetMap неповні й можуть бути застарілими: висоти мостів, обмеження маси й ЛЕП \
         треба звіряти на місці (лідаром) і у власників споруд. Відсутність обмеження в карті не означає, що його немає.\n\n",
    );
    s.push_str("## Рельєф\n\n");
    s.push_str(dem_note.unwrap_or(COPERNICUS_DEM));
    s.push_str(
        "\n\nCopernicus DEM — це модель поверхні (DSM): разом з висотою землі вона містить будинки й дерева. \
         Для ухилів доріг і звірки з рельєфом це похибка в кілька метрів поруч із забудовою й лісом.\n",
    );
    s
}
