#!/usr/bin/env python3
"""Генерує ДЕМО-дані в data/: вигадану дорожню мережу біля Києва, вигадані небезпечні зони, синтетичний рельєф.
Усі об'єкти вигадані й не відповідають реальним дорогам, спорудам чи зонам мінної небезпеки."""
import json, math, os, sys

out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "data")
DEMO = "ДЕМО-дані: вигадано для перевірки програми, не реальні"

def line(name, coords, **props):
    p = {"name": name, "source": DEMO}
    p.update(props)
    return {"type": "Feature", "properties": p, "geometry": {"type": "LineString", "coordinates": [[lon, lat] for lat, lon in coords]}}

A = (50.400, 30.500)   # база в Києві
A2 = (50.380, 30.480)  # виїзд з міста
B = (50.300, 30.400)
B2 = (50.270, 30.380)
B3 = (50.260, 30.372)
C = (50.150, 30.300)
D = (50.000, 30.200)
E = (49.800, 30.110)   # місце призначення
F = (50.250, 30.550)
F2 = (50.180, 30.510)
F3 = (50.170, 30.505)
G = (50.100, 30.450)
H = (49.950, 30.080)
J = (49.920, 30.330)
J2 = (49.860, 30.250)

roads = [
    line("вул. Базова (демо)", [A, A2], region="м. Київ", urban=True, highway="primary"),
    line("Траса Т-01 (демо)", [A2, B], region="Київська", highway="trunk"),
    line("Траса Т-01 (демо)", [B, B2], region="Київська", highway="trunk"),
    line("Шляхопровід над залізницею (демо)", [B2, B3], region="Київська", bridge="yes", maxheight=4.2, maxweight=80, highway="trunk"),
    line("Траса Т-01 (демо)", [B3, C], region="Київська", highway="trunk"),
    line("Траса Т-01 (демо)", [C, D], region="Київська", highway="trunk"),
    line("Траса Т-01 (демо)", [D, E], region="Київська", highway="trunk"),
    line("Об'їзна О-02 (демо)", [B, F, F2], region="Київська", highway="secondary"),
    line("Міст через річку (демо)", [F2, F3], region="Київська", bridge="yes", maxweight=60, highway="secondary"),
    line("Об'їзна О-02 (демо)", [F3, G], region="Київська", highway="secondary", rail_crossing=True, power_line_height_m=6.5),
    line("Об'їзна О-02 (демо)", [G, D], region="Київська", highway="secondary"),
    line("Польова дорога (демо)", [C, H, E], region="Київська", highway="track", surface="dirt"),
    line("Обхідна О-03 (демо)", [D, J, J2, E], region="Київська", highway="secondary"),
]
json.dump({"type": "FeatureCollection", "features": roads}, open(os.path.join(out, "roads_demo.geojson"), "w"), ensure_ascii=False, indent=1)

def square(lat, lon, dlat, dlon):
    return [[[lon - dlon, lat - dlat], [lon + dlon, lat - dlat], [lon + dlon, lat + dlat], [lon - dlon, lat + dlat], [lon - dlon, lat - dlat]]]

hz = [
    {"type": "Feature", "properties": {"id": "ДЕМО-мінна-зона-1", "kind": "mine_suspected", "source": DEMO, "source_date": "2026-12-18",
     "note": "Вигадана зона для демонстрації обходу. Реальні зони — лише з мапи ДСНС."},
     "geometry": {"type": "Polygon", "coordinates": square(49.90, 30.155, 0.015, 0.02)}},
    {"type": "Feature", "properties": {"id": "ДЕМО-ліс-1", "kind": "forest", "source": DEMO, "source_date": "2026-12-18"},
     "geometry": {"type": "Polygon", "coordinates": square(50.05, 30.10, 0.03, 0.04)}},
    {"type": "Feature", "properties": {"id": "ДЕМО-насип-1", "kind": "embankment", "source": DEMO, "source_date": "2026-12-18"},
     "geometry": {"type": "Polygon", "coordinates": square(49.98, 30.40, 0.004, 0.02)}},
]
json.dump({"type": "FeatureCollection", "features": hz}, open(os.path.join(out, "hazards_demo.geojson"), "w"), ensure_ascii=False, indent=1)

# синтетичний рельєф: 0.005° (~500 м) на клітинку
x0, y0, cell, nc, nr = 30.0, 49.70, 0.005, 130, 150
rows = []
for r in range(nr):
    lat = y0 + (nr - 1 - r + 0.5) * cell
    vals = []
    for c in range(nc):
        lon = x0 + (c + 0.5) * cell
        h = 160 + 25 * math.sin(lat * 40) * math.cos(lon * 35) + 10 * math.sin((lat + lon) * 90)
        vals.append(f"{h:.1f}")
    rows.append(" ".join(vals))
with open(os.path.join(out, "dem_demo.asc"), "w") as f:
    f.write(f"ncols {nc}\nnrows {nr}\nxllcorner {x0}\nyllcorner {y0}\ncellsize {cell}\nNODATA_value -9999\n")
    f.write("\n".join(rows) + "\n")

# ---- ДЕМО-місцевість біля місця призначення (як після `oversize maps fetch --satellite-only`) ----
# Коди класів як в ESA WorldCover: 10 ліс, 30 луки, 40 рілля, 50 забудова, 80 вода, 90 болото.
# Усе вигадано: це не справжня карта покриву.
tdir = os.path.join(out, "terrain_demo")
for sub in ("landcover", "water"):
    os.makedirs(os.path.join(tdir, sub), exist_ok=True)
tx0, ty0, dx, dy, tnc, tnr = 30.06, 49.77, 0.00035, 0.00025, 343, 280

def m(dlat, dlon, lat):
    return math.hypot(dlat * 111320, dlon * 111320 * math.cos(math.radians(lat)))

def stream_lat(lon):
    # струмок із заходу на схід, перетинає трасу Т-01 північніше міста
    return 49.807 + 0.0015 * math.sin(lon * 300)

lc_rows, oc_rows, se_rows = [], [], []
for r in range(tnr):
    lat = ty0 + (tnr - 1 - r + 0.5) * dy
    lc, oc, se = [], [], []
    for c in range(tnc):
        lon = tx0 + (c + 0.5) * dx
        code = 40
        if math.sin(lat * 900) * math.cos(lon * 700) > 0.55:
            code = 30
        if m(lat - 49.800, lon - 30.110, lat) < 600:
            code = 50                                   # містечко біля кінця маршруту
        if 49.815 <= lat <= 49.830 and 30.110 <= lon <= 30.170:
            code = 10                                   # ліс, крізь який ідуть траса й обхідна
        if m(lat - 49.7935, lon - 30.1245, lat) < 150:
            code = 10                                   # гай посеред поля
        d = abs(lat - stream_lat(lon)) * 111320
        o, mo = 0, 0
        if d < 15:
            code, o, mo = 80, 95, 12
        elif d < 70:
            code, o, mo = 90, 25, 3
        elif d < 140:
            o, mo = 8, 1
        lc.append(str(code)); oc.append(str(o)); se.append(str(mo))
    lc_rows.append(" ".join(lc)); oc_rows.append(" ".join(oc)); se_rows.append(" ".join(se))
hdr = f"ncols {tnc}\nnrows {tnr}\nxllcorner {tx0}\nyllcorner {ty0}\ndx {dx}\ndy {dy}\nNODATA_value 0\n"
open(os.path.join(tdir, "landcover", "landcover_demo.asc"), "w").write(hdr + "\n".join(lc_rows) + "\n")
# у воді 0 — «не вода», тому NODATA тут 255, як у файлах JRC
whdr = hdr.replace("NODATA_value 0", "NODATA_value 255")
open(os.path.join(tdir, "water", "occurrence_demo.asc"), "w").write(whdr + "\n".join(oc_rows) + "\n")
open(os.path.join(tdir, "water", "seasonality_demo.asc"), "w").write(whdr + "\n".join(se_rows) + "\n")

def feat(props, geom):
    props = dict(props, source=DEMO)
    return {"type": "Feature", "properties": props, "geometry": geom}

obstacles = [
    feat({"kind": "рів / канава"}, {"type": "LineString", "coordinates": [[30.1185, 49.7975], [30.1185, 49.7870]]}),
    feat({"kind": "насип"}, {"type": "LineString", "coordinates": [[30.1215, 49.7915], [30.1360, 49.7915]]}),
]
json.dump({"type": "FeatureCollection", "features": obstacles}, open(os.path.join(tdir, "obstacles_demo.geojson"), "w"), ensure_ascii=False, indent=1)
marks = [
    feat({"kind": "антидронова сітка", "date": "2026-12-20", "note": "ДЕМО: висоту не міряли"},
         {"type": "Point", "coordinates": [30.4775, 50.135]}),
    feat({"kind": "сітка", "height_m": 4.6, "date": "2026-12-19", "note": "ДЕМО: виміряно рулеткою"},
         {"type": "LineString", "coordinates": [[30.175, 49.945], [30.165, 49.925]]}),
]
json.dump({"type": "FeatureCollection", "features": marks}, open(os.path.join(tdir, "overhead_marks_demo.geojson"), "w"), ensure_ascii=False, indent=1)
# зміни після 2021 (як після `oversize maps changes`): коди 1 без змін, 10 ліс зник, 20 рослинність знищено, 30 нова вода
os.makedirs(os.path.join(tdir, "changes"), exist_ok=True)
crows = []
for r in range(tnr):
    lat = ty0 + (tnr - 1 - r + 0.5) * dy
    row = []
    for c in range(tnc):
        lon = tx0 + (c + 0.5) * dx
        v = 1
        if 49.818 <= lat <= 49.824 and 30.150 <= lon <= 30.166:
            v = 10                                      # вирубка в лісі біля обхідної
        if m(lat - 49.7950, lon - 30.1300, lat) < 120:
            v = 20                                      # вигоріла чи перекопана ділянка на луках
        if m(lat - 49.7880, lon - 30.1150, lat) < 90:
            v = 30                                      # нова вода
        row.append(str(v))
    crows.append(" ".join(row))
open(os.path.join(tdir, "changes", "changes_demo.asc"), "w").write(hdr + "\n".join(crows) + "\n")
scene = lambda i, d: {"id": i, "date": d, "cloud_pct": 0.0, "scale": 0.0001, "offset": 0.0}
json.dump({"tile": "ДЕМО (вигадано)", "before": scene("ДЕМО-2021", "2021-08-15"), "after": scene("ДЕМО-2025", "2025-08-31"),
           "thresholds": {"forest_dnbr": 0.27, "forest_nbr_before": 0.3, "veg_dnbr": 0.35, "veg_nbr_before": 0.2, "min_neighbours": 2},
           "counts": {}, "unknown_cells": 0, "attribution": [DEMO]},
          open(os.path.join(tdir, "changes", "changes_demo.json"), "w"), ensure_ascii=False, indent=1)
open(os.path.join(tdir, "README.md"), "w").write(
    "# ДЕМО-місцевість (вигадана)\n\n"
    "Те саме розташування файлів, що й після `oversize maps fetch` для справжніх даних: `landcover/` (коди ESA WorldCover),\n"
    "`water/` (`occurrence`, `seasonality` як у JRC Global Surface Water), `obstacles_demo.geojson` (як terrain.geojson з OSM),\n"
    "`overhead_marks_demo.geojson` — власні позначки над дорогою (антидронові сітки), `changes/` — зміни після 2021 року\n"
    "(як після `oversize maps changes`). Усе вигадано для перевірки програми.\n")
print("готово:", out)
