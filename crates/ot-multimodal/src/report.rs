//! Звіт порівняння варіантів (Markdown українською) і GeoJSON усіх варіантів.

use crate::overhead::OverheadStatus;
use crate::plan::{Comparison, Part};
use crate::vehicles::VesselLoading;
use ot_maps::Mode;
use serde_json::{json, Value};
use std::fmt::Write as _;

pub fn hours(h: f64) -> String {
    if h < 48.0 {
        format!("{h:.1} год")
    } else {
        format!("{h:.0} год (≈{:.1} доби)", h / 24.0)
    }
}

impl Comparison {
    pub fn to_markdown(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(
            s,
            "# Порівняння варіантів перевезення: {}\n\n\
             > ЧЕРНЕТКА для перевірки. Час — оцінка за припущеннями (швидкості, тривалість перевантаження й подачі вагона чи судна), \
             а не обіцянка. Умови залізниці, порту й власників ліній визначають вони самі.\n",
            self.shipment
        );
        if let Some(i) = self.recommended {
            let o = &self.options[i];
            let _ = writeln!(
                s,
                "**Найкращий за оцінкою:** {} — {}, перевантажень: {}, місць «заміряти»: {}, окремих погоджень над шляхом: {}.\n",
                o.label,
                hours(o.total_hours),
                o.transfers.len(),
                o.unknowns,
                o.coordinations
            );
        }
        s.push_str("| Варіант | Час | Дорога, км | Залізниця, км | Вода, км | Перевантажень | Заміряти | Погодження над шляхом | Кроків дозволів |\n|---|---|---|---|---|---|---|---|---|\n");
        for o in &self.options {
            let km = |m: Mode| {
                o.km_by_mode
                    .get(m.label_uk())
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "—".into())
            };
            let _ = writeln!(
                s,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                o.label,
                hours(o.total_hours),
                km(Mode::Road),
                km(Mode::Rail),
                km(Mode::Water),
                o.transfers.len(),
                o.unknowns,
                o.coordinations,
                o.permits.items.len()
            );
        }
        if !self.rejected.is_empty() {
            s.push_str("\n## Що не підійшло\n\n");
            for (k, v) in &self.rejected {
                let _ = writeln!(s, "- **{k}:** {v}");
            }
        }
        if !self.rail_loads.is_empty() || !self.water_loads.is_empty() {
            s.push_str("\n## Як вантаж стоїть на вагоні й судні\n\n");
            for r in &self.rail_loads {
                let state = match (r.feasible, r.within_gauge) {
                    (false, _) => "не підходить",
                    (true, Some(true)) => "у габариті навантаження",
                    (true, Some(false)) => "негабаритний",
                    (true, None) => "габарит країни не заданий",
                };
                let _ = writeln!(
                    s,
                    "- **{}** (колія {} мм): верх вантажу {:.2} м над головкою рейки, напівширина {:.3} м, навантаження на вісь {:.1} т — {state}{}",
                    r.wagon,
                    r.gauge_mm,
                    r.top_m,
                    r.half_width_m,
                    r.axle_t,
                    if r.notes.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", r.notes.join("; "))
                    }
                );
            }
            for w in &self.water_loads {
                let state = if w.feasible {
                    "підходить".to_string()
                } else {
                    format!(
                        "не підходить: {}",
                        w.notes
                            .iter()
                            .filter(|n| !n.contains("наближена оцінка"))
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("; ")
                    )
                };
                let _ = writeln!(
                    s,
                    "- **{}** ({}): осадка ≈{:.2} м, висота над водою ≈{:.2} м — {state}",
                    w.vessel,
                    match w.loading {
                        VesselLoading::RoRo => "автопоїзд заїжджає",
                        VesselLoading::Lifted => "вантаж краном",
                    },
                    w.draught_m,
                    w.air_draught_m,
                );
            }
            s.push_str(
                "\nОсадка й висота над водою — наближені оцінки; точні дає власник судна.\n",
            );
        }
        for (n, o) in self.options.iter().enumerate() {
            let _ = writeln!(s, "\n## {}. {}\n", n + 1, o.label);
            let _ = writeln!(
                s,
                "Час: {} (рух {}, перевантаження й подача {}).\n",
                hours(o.total_hours),
                hours(o.moving_hours),
                hours(o.handling_hours)
            );
            for (k, part) in o.order.iter().enumerate() {
                match *part {
                    Part::Leg(i) => {
                        let l = &o.legs[i];
                        let _ = writeln!(
                            s,
                            "{}. **{}**, {} → {}: {:.1} км, {} — {}. {}",
                            k + 1,
                            l.mode.label_uk(),
                            l.from,
                            l.to,
                            l.length_km,
                            hours(l.hours),
                            l.vehicle,
                            l.ways.join(" → ")
                        );
                        for nte in &l.notes {
                            let _ = writeln!(s, "   - {nte}");
                        }
                    }
                    Part::Transfer(i) => {
                        let t = &o.transfers[i];
                        let _ = writeln!(
                            s,
                            "{}. **Перевантаження** — {}: {} → {}, {}, {}",
                            k + 1,
                            t.terminal,
                            t.from,
                            t.to,
                            t.method,
                            hours(t.hours)
                        );
                        for nte in &t.notes {
                            let _ = writeln!(s, "   - {nte}");
                        }
                    }
                }
            }
            if !o.overhead.is_empty() {
                s.push_str("\n### Перешкоди над шляхом\n\n| Де | Що | Висота, м | Потрібно, м | Що робити |\n|---|---|---|---|---|\n");
                for c in &o.overhead {
                    let _ = writeln!(
                        s,
                        "| {} «{}» ({:.5}, {:.5}) | {}{} | {} | {:.2} | {}{} |",
                        c.mode.label_uk(),
                        c.place,
                        c.at.lat,
                        c.at.lon,
                        c.kind.label_uk(),
                        c.voltage_kv
                            .map(|v| format!(" {v:.0} кВ"))
                            .unwrap_or_default(),
                        c.height_m
                            .map(|h| format!("{h:.2}"))
                            .unwrap_or_else(|| "невідомо".into()),
                        c.need_m,
                        c.status.label_uk(),
                        if c.note.is_empty() {
                            String::new()
                        } else {
                            format!(". {}", c.note)
                        }
                    );
                }
                let steps = o
                    .overhead
                    .iter()
                    .filter(|c| c.status == OverheadStatus::Lift)
                    .count();
                if steps > 0 {
                    let _ = writeln!(
                        s,
                        "\nПідняття чи відключення дротів — окремий крок у плані дозволів: {steps} місць, кожне з власником лінії."
                    );
                }
            }
            if !o.risks.is_empty() {
                s.push_str("\n### Ризики й попередження\n\n");
                for r in &o.risks {
                    let _ = writeln!(s, "- {r}");
                }
            }
            s.push_str("\n### План дозволів (Публіцист)\n\n");
            for (k, &i) in o.permits.top3.iter().enumerate() {
                let it = &o.permits.items[i];
                let _ = writeln!(
                    s,
                    "{}. **{}** — куди: {}; наступний крок: {}",
                    k + 1,
                    it.what,
                    it.authority,
                    it.next_step
                );
            }
            let rest: Vec<String> = o
                .permits
                .items
                .iter()
                .enumerate()
                .filter(|(i, _)| !o.permits.top3.contains(i))
                .map(|(_, it)| it.what.clone())
                .collect();
            if !rest.is_empty() {
                let _ = writeln!(s, "\nІнші кроки: {}.", rest.join("; "));
            }
        }
        if !self.warnings.is_empty() {
            s.push_str("\n## Попередження\n\n");
            for w in &self.warnings {
                let _ = writeln!(s, "- {w}");
            }
        }
        s.push_str("\n## Припущення й статус правил\n\n");
        let _ = writeln!(s, "- {}", self.assumptions);
        for r in &self.rules_status {
            let _ = writeln!(s, "- {r}");
        }
        s.push_str("- Перед проїздом під будь-якими дротами, сітками чи спорудами — замір висоти лідаром; якщо менше потрібного — СТОП.\n");
        if !self.attribution.is_empty() {
            s.push_str("\n## Джерела даних\n\n");
            for a in &self.attribution {
                let _ = writeln!(s, "- {a}");
            }
        }
        s
    }

    /// Усі варіанти: ділянки (лінії з `option`, `mode`) і перешкоди над шляхом (точки зі `status`).
    pub fn to_geojson(&self) -> Value {
        let mut f = Vec::new();
        for (n, o) in self.options.iter().enumerate() {
            for l in &o.legs {
                f.push(json!({
                    "type": "Feature",
                    "geometry": {"type": "LineString", "coordinates": l.polyline.iter().map(|p| [p.lon, p.lat]).collect::<Vec<_>>()},
                    "properties": {"option": n + 1, "label": o.label, "mode": l.mode, "vehicle": l.vehicle,
                        "from": l.from, "to": l.to, "length_km": (l.length_km * 10.0).round() / 10.0,
                        "recommended": self.recommended == Some(n)}
                }));
            }
            for c in &o.overhead {
                f.push(json!({
                    "type": "Feature",
                    "geometry": {"type": "Point", "coordinates": [c.at.lon, c.at.lat]},
                    "properties": {"option": n + 1, "kind": c.kind, "label_uk": c.kind.label_uk(), "mode": c.mode,
                        "height_m": c.height_m, "need_m": c.need_m, "status": c.status.label_uk(), "place": c.place}
                }));
            }
        }
        json!({"type": "FeatureCollection", "features": f, "attribution": self.attribution})
    }
}
