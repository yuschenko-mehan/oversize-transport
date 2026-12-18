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
print("готово:", out)
