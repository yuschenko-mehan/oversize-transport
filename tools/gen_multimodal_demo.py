#!/usr/bin/env python3
"""Генерує ДЕМО-дані для мультимодального плану в data/multimodal/: дороги, залізницю, водний шлях,
точки перевантаження, вагони й судна. Усе вигадане: назви з позначкою «демо», координати приблизні,
висоти, крани, глибини й характеристики вагонів і суден не є реальними даними."""
import json, os, sys

out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "data", "multimodal")
os.makedirs(out, exist_ok=True)
DEMO = "ДЕМО-дані: вигадано для перевірки програми, не реальні"

def mid(a, b, t=0.5):
    return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)

def ov(kind, p, **kw):
    d = {"kind": kind, "lat": round(p[0], 7), "lon": round(p[1], 7), "source": DEMO}
    d.update(kw)
    return d

def line(name, coords, **props):
    p = {"name": name, "source": DEMO}
    p.update(props)
    return {"type": "Feature", "properties": p,
            "geometry": {"type": "LineString", "coordinates": [[lon, lat] for lat, lon in coords]}}

def fc(features):
    return {"type": "FeatureCollection", "features": features}

def dump(name, obj):
    with open(os.path.join(out, name), "w", encoding="utf-8") as f:
        json.dump(obj, f, ensure_ascii=False, indent=1)

A = (50.400, 30.500)    # база в Києві
A1 = (50.420, 30.530)
KP = (50.470, 30.520)   # річковий порт (демо)
DA = (50.440, 30.640)   # вантажна станція (демо)
M1 = (50.200, 30.900)
M2 = (49.950, 31.250)
M3 = (49.760, 31.420)
L1 = (50.050, 31.300)
D1 = (50.550, 31.200)
D1b = (50.540, 31.230)
D2 = (50.100, 31.700)
Z = (49.745, 31.470)    # місце призначення
KNP = (49.760, 31.460)  # причал (демо)
KNS = (49.752, 31.440)  # станція (демо)

roads = [
    line("вул. Базова (демо)", [A, A1], region="м. Київ", urban=True, highway="primary"),
    line("Під'їзд до порту (демо)", [A1, KP], region="м. Київ", urban=True, highway="secondary"),
    line("Під'їзд до станції (демо)", [A1, DA], region="м. Київ", urban=True, highway="secondary"),
    line("Траса М-демо", [A1, M1], region="Київська", highway="trunk", power_line_crossing=True),
    line("Траса М-демо", [M1, M2], region="Київська", highway="trunk"),
    line("Траса М-демо", [M2, M3], region="Черкаська", highway="trunk"),
    line("Лісова дорога (демо)", [M1, L1], region="Київська", highway="secondary"),
    line("Лісова дорога (демо)", [L1, M3], region="Черкаська", highway="secondary", power_line_height_m=5.2),
    line("Далека об'їзна (демо)", [A1, D1], region="Київська", highway="secondary"),
    line("Далека об'їзна (демо)", [D1, D1b], region="Київська", highway="secondary", power_line_height_m=4.0),
    line("Далека об'їзна (демо)", [D1b, D2], region="Черкаська", highway="secondary"),
    line("Далека об'їзна (демо)", [D2, M3], region="Черкаська", highway="secondary"),
    line("Під'їзд у Каневі (демо)", [M3, Z], region="Черкаська", urban=True, highway="primary"),
    line("До причалу (демо)", [Z, KNP], region="Черкаська", urban=True, highway="residential"),
    line("До станції (демо)", [Z, KNS], region="Черкаська", urban=True, highway="residential"),
]

R1 = (50.100, 30.800)
MY = (49.660, 31.010)
rail = [
    line("Під'їзна колія порту (демо)", [KP, DA], railway="rail", gauge="1520", service="spur"),
    line("Дарниця — Миронівка (демо)", [DA, R1], railway="rail", gauge="1520", electrified="contact_line",
         voltage="3000", frequency="0", usage="main",
         overhead=[ov("bridge", mid(DA, R1), name="шляхопровід над колією (демо, висота невідома)")]),
    line("Дарниця — Миронівка (демо)", [R1, MY], railway="rail", gauge="1520", electrified="contact_line",
         voltage="3000", frequency="0", usage="main"),
    line("Миронівка — Канів (демо)", [MY, KNS], railway="rail", gauge="1520", usage="branch",
         overhead=[ov("power_line", mid(MY, KNS), height_m=9.0, voltage_kv=110, name="ЛЕП 110 кВ (демо)")]),
]

W1 = (50.300, 30.650)
W2 = (50.050, 30.980)
W3 = (49.800, 31.400)
W4 = (49.785, 31.430)
water = [
    line("Дніпро (демо)", [KP, W1], waterway="river", CEMT="Va", maxdraught=2.6,
         overhead=[ov("bridge", mid(KP, W1, 0.3), height_m=9.0, name="міст (демо)"),
                   ov("power_line", mid(KP, W1, 0.7), height_m=22.0, voltage_kv=330, name="перехід ЛЕП 330 кВ (демо)")]),
    line("Дніпро (демо)", [W1, W2], waterway="river", CEMT="Va", maxdraught=2.6),
    line("Дніпро (демо)", [W2, W3], waterway="river", CEMT="Va", maxdraught=2.6),
    line("Канівський шлюз (демо)", [W3, W4], waterway="river", lock=True, maxlength=270, maxwidth=18, maxdraught=2.6,
         lock_name="Канівський (демо; камера 270×18 м за даними РІС, 2020)"),
    line("Дніпро (демо)", [W4, KNP], waterway="river", CEMT="Va", maxdraught=2.6),
    line("Дніпро нижче (демо)", [KNP, (49.400, 32.000)], waterway="river", closed=True,
         closed_reason="демо-позначка закритої ділянки"),
]

def terminal(tid, name, p, modes, equipment, gauges=None, quay=None, verified=True, note=""):
    props = {"id": tid, "name": name, "modes": modes, "equipment": equipment, "verified": verified,
             "source": DEMO, "note": note}
    if gauges:
        props["gauges_mm"] = gauges
    if quay is not None:
        props["quay_max_draught_m"] = quay
    return {"type": "Feature", "properties": props, "geometry": {"type": "Point", "coordinates": [p[1], p[0]]}}

terminals = [
    terminal("kp", "Річковий порт Київ (демо)", KP, ["road", "water", "rail"],
             [{"kind": "crane", "capacity_t": 40}, {"kind": "roro_ramp", "capacity_t": 80}], gauges=[1520], quay=3.0),
    terminal("da", "Вантажна станція Дарниця (демо)", DA, ["road", "rail"],
             [{"kind": "end_ramp", "capacity_t": 60}, {"kind": "crane", "capacity_t": 25}], gauges=[1520]),
    terminal("knp", "Причал Канів (демо)", KNP, ["road", "water"],
             [{"kind": "roro_ramp", "capacity_t": 60}, {"kind": "crane", "capacity_t": 30}], quay=2.5),
    terminal("kns", "Станція Канів (демо)", KNS, ["road", "rail"],
             [{"kind": "end_ramp"}], gauges=[1520], verified=False,
             note="допустима маса на рампі невідома"),
]

vehicles = {
    "wagons": [
        {"id": "platform4", "name": "Платформа 4-вісна (демо)", "gauge_mm": 1520, "deck_height_m": 1.30,
         "deck_length_m": 13.4, "deck_width_m": 2.87, "payload_t": 70, "tare_t": 21, "axles": 4,
         "source": DEMO, "note": "значення вигадані — заповніть з паспорта вагона"},
        {"id": "lowdeck8", "name": "Транспортер з низькою площадкою (демо)", "gauge_mm": 1520, "deck_height_m": 0.90,
         "deck_length_m": 9.0, "deck_width_m": 3.0, "payload_t": 120, "tare_t": 50, "axles": 8,
         "source": DEMO, "note": "значення вигадані — заповніть з паспорта вагона"},
    ],
    "vessels": [
        {"id": "deckbarge", "name": "Баржа-площадка з рампою (демо)", "length_m": 76, "beam_m": 14, "hull_depth_m": 2.6,
         "light_draught_m": 0.5, "max_draught_m": 2.2, "payload_t": 1000, "roro": True,
         "source": DEMO, "note": "значення вигадані — заповніть з документів судна"},
        {"id": "pontoon", "name": "Понтон (демо)", "length_m": 30, "beam_m": 9, "hull_depth_m": 1.8,
         "light_draught_m": 0.3, "max_draught_m": 1.2, "payload_t": 150, "roro": False,
         "source": DEMO, "note": "значення вигадані"},
    ],
}

def mark(kind, p, **kw):
    props = {"kind": kind, "source": DEMO}
    props.update(kw)
    return {"type": "Feature", "properties": props, "geometry": {"type": "Point", "coordinates": [p[1], p[0]]}}

# позначки над дорогою у форматі `route --overhead-marks` / RoadNetwork::apply_overhead_marks
marks = fc([
    mark("сітка", mid(A, A1), height_m=4.6, date="2026-12-20", note="на під'їзді (демо, заміряно лідаром)"),
    mark("сітка", mid(M1, M2), height_m=4.35, date="2026-12-20", note="на трасі (демо, заміряно лідаром)"),
    mark("крони", mid(M1, L1), height_m=4.2, date="2026-12-20", note="гілки над лісовою дорогою (демо, заміряно)"),
])

dump("roads.geojson", fc(roads))
dump("rail.geojson", fc(rail))
dump("water.geojson", fc(water))
dump("terminals.geojson", fc(terminals))
dump("vehicles.json", vehicles)
dump("overhead_marks.geojson", marks)
with open(os.path.join(out, "README.md"), "w", encoding="utf-8") as f:
    f.write("# Демо-дані мультимодального плану\n\n" + __doc__ + "\n\n"
            "Згенеровано `python3 tools/gen_multimodal_demo.py`. Сценарій: бульдозер на тралі з бази в Києві до Канева. "
            "Дорогами не проїхати (сітка 4,35 м, гілки 4,2 м, ЛЕП 10 кВ на 4,0 м), тож система порівнює залізницю й воду; "
            "з `--allow-power-line-lift` з'являється дорожній варіант з окремим кроком «підняти дроти».\n")
print("ok:", out)
