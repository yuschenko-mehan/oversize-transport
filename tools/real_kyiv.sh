#!/usr/bin/env bash
# Справжні офлайн-карти для Київщини: завантаження, імпорт, маршрут і навігація без GPS.
# Мережа потрібна лише на кроці 1 (один раз). Дані лягають у data/real (є в .gitignore) або в $OT_DATA_DIR.
#
#   tools/real_kyiv.sh            # усе
#   tools/real_kyiv.sh --dem-only # лише рельєф (≈ 400 МБ), без OpenStreetMap
#   tools/real_kyiv.sh --satellite-only # лише супутникові карти покриву й води (≈ 450 МБ)
#
# Ліцензії: OpenStreetMap — ODbL 1.0 (© OpenStreetMap contributors); Copernicus DEM GLO-30 — безоплатно з атрибуцією;
# ESA WorldCover — CC BY 4.0; JRC Global Surface Water — безоплатно, «Source: EC JRC/Google».
set -euo pipefail
cd "$(dirname "$0")/.."
DATA="${OT_DATA_DIR:-data/real}"
BIN="cargo run --release --quiet --bin oversize --"

$BIN maps fetch --area kyiv --dir "$DATA" "$@"
# зміни після 2021 за свіжими знімками Sentinel-2 (≈ 360 МБ завантаження на тайл, після обробки видаляються):
#   OT_CHANGES=1 tools/real_kyiv.sh
if [ "${OT_CHANGES:-0}" = 1 ] && [ -d "$DATA/landcover" ]; then
  $BIN maps changes --area kyiv --dir "$DATA"
fi

if [ -f "$DATA/osm/ukraine-latest.osm.pbf" ]; then
  $BIN maps import --osm "$DATA/osm/ukraine-latest.osm.pbf" --area kyiv --out "$DATA/kyiv"
  # база в Києві → Біла Церква, бульдозер на тралі 3,9 × 4,3 м, 52 т
  TERRAIN=()
  if [ -d "$DATA/landcover" ]; then
    TERRAIN=(--terrain "$DATA" --obstacles "$DATA/kyiv/terrain.geojson")
  fi
  $BIN route --shipment data/shipments/bulldozer_lowbed.json \
    --roads "$DATA/kyiv/roads.geojson" --dem "$DATA/dem/copernicus" ${TERRAIN[@]+"${TERRAIN[@]}"} \
    --from 50.4501,30.5234 --to 49.7968,30.1311 --out out/real
  $BIN localize-sim --route out/real/marshrut.geojson \
    --landmarks "$DATA/kyiv/landmarks.geojson" --dem "$DATA/dem/copernicus" --length-km 30
fi
$BIN demo --real "$DATA" --out out/demo
