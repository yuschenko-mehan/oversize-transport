# Тестові фрагменти

* `mini.osm`, `mini.osm.pbf` — **вигадана** дорожня мережа у форматі OpenStreetMap (XML і той самий вміст у PBF)
  для перевірки імпортера: міст, дорога під залізничним мостом, ЛЕП, переїзд, обмежувач висоти, одностороння,
  заборона для вантажівок, ґрунтовка, відірваний шматок. Це не копія реальної карти.
* `copernicus_kyiv_excerpt.tif` — справжня вирізка 96×96 клітинок з тайлу Copernicus DEM GLO-30 N50E030
  (правий берег Дніпра в Києві). Copernicus DEM GLO-30: © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH
  2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved.
* `worldcover_irpin_excerpt.tif` — справжня вирізка 240×360 клітинок (50.42–50.44° пн. ш., 30.22–30.25° сх. д., заплава Ірпеня)
  з тайлу ESA WorldCover 10 m 2021 v200 N48E030, записана так само, як оригінал: палітра, DEFLATE, плитки.
  © ESA WorldCover project / Contains modified Copernicus Sentinel data (2021) processed by ESA WorldCover consortium. CC BY 4.0.
* `gsw_occurrence_irpin_excerpt.tif`, `gsw_seasonality_irpin_excerpt.tif` — та сама ділянка (80×120 клітинок) з тайлів
  JRC Global Surface Water v1.4 (30E_60N), перезаписана з DEFLATE замість LZW. Source: EC JRC/Google.
* `terrain.osm` — **вигаданий** фрагмент OSM для перевірки імпорту перешкод поза дорогою (рів, насип, болото, окоп, огорожа, струмок).
* `s2_changes_36UUA_excerpt.tif` + `.json` — справжня вирізка 100×100 клітинок (2 × 2 км, UTM 36N) результату
  `oversize maps changes` для тайла 36UUA (15.08.2021 → 31.08.2025). Contains modified Copernicus Sentinel data (2021, 2025).
