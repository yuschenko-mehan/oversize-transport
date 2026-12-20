# Навігація без GPS на справжньому рельєфі (20.12.2026)

Маршрут — демо-маршрут з бази в Києві на південь (дороги вигадані), рельєф — справжні тайли Copernicus DEM GLO-30.
Датчики (одометрія, барометр, GNSS з підміною й глушінням) симульовані. Орієнтирів OpenStreetMap тут немає — витяг OSM у цьому середовищі не завантажувався.

Команда:

```
oversize maps fetch --dem-only --area kyiv
oversize localize-sim --route examples/demo-output/marshrut.geojson --dem data/real/dem/copernicus --length-km 30 --seed 7
```

```
Рельєф: 2 тайл(ів), 3.9 млн клітинок
Навігація вздовж маршруту з карти: 30.0 км за 2500 с
  орієнтирів з карти біля маршруту: 0; звірок лідара: 0; звірок з рельєфом: 29 (відкинуто як неоднозначні: 27)
  похибка: в кінці 4.7 м (злиття) проти 673.3 м (лише одометрія); середня 66.3 м, найбільша 268.2 м
  GNSS: прийнято 854, відкинуто/підміна 1396, глушіння 250, прийнято підмінених: 0
  (датчики симульовані; рельєф справжній, орієнтирів немає)
  Copernicus DEM GLO-30: © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved
```

Перевірка висот (`oversize maps dem-probe`): Майдан Незалежності, центр Білої Церкви, Печерськ, Чорнобиль:

```
Рельєф: 3 тайл(ів), 7.8 млн клітинок
  50.45010,30.52340: 153.4 м
  49.79680,30.13110: 168.3 м
  50.43700,30.55900: 175.4 м
  51.27630,30.22190: 127.4 м
  Copernicus DEM GLO-30: © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved
```
