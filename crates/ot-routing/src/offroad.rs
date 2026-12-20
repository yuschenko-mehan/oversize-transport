//! Під'їзд поза дорогою: від краю дороги до майданчика (будова, поле, база) за супутниковою картою покриву.
//!
//! Сітка з кроком 10 м навколо двох точок, пошук A* по 8 сусідах. Ліс, чагарник, вода, болото, заплави,
//! рови й насипи з OSM, мінні зони й круті схили — непрохідні; луки, рілля, голий ґрунт, забудова —
//! лише **умовно** проїзні. Результат ніколи не означає, що ділянка безпечна: лише що за відкритими
//! даними там немає відомих перешкод. Що на цих даних не видно — [`ot_maps::terrain::LIMITS_UK`].

use crate::RoutingOptions;
use ot_core::geo::{point_in_ring, Pt};
use ot_core::{Convoy, Error, LatLon, LocalFrame, Result};
use ot_hazards::{HazardIndex, MINE_DISCLAIMER};
use ot_maps::terrain::{Passability, LIMITS_UK};
use ot_maps::{ElevationModel, Terrain};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

/// Відрізок під'їзду поза дорогою.
#[derive(Clone, Debug, Serialize)]
pub struct AccessPlan {
    /// «від місця відправлення до дороги» або «від дороги до місця призначення».
    pub label: String,
    pub from: LatLon,
    pub to: LatLon,
    pub polyline: Vec<LatLon>,
    pub length_m: f64,
    /// Скільки метрів якою місцевістю.
    pub by_terrain: BTreeMap<String, f64>,
    /// Умови, без яких їхати не можна (згода власника, суха погода, плити під колеса…).
    pub conditions: Vec<String>,
    pub warnings: Vec<String>,
    pub attribution: Vec<String>,
}

#[derive(PartialEq)]
struct Node {
    f: f64,
    i: usize,
}
impl Eq for Node {}
impl Ord for Node {
    fn cmp(&self, o: &Self) -> Ordering {
        o.f.total_cmp(&self.f).then(self.i.cmp(&o.i))
    }
}
impl PartialOrd for Node {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// Пошук під'їзду з `from` у `to` поза дорогами.
#[allow(clippy::too_many_arguments)]
pub fn plan_access(
    terrain: &Terrain,
    dem: Option<&dyn ElevationModel>,
    hazards: &HazardIndex,
    from: LatLon,
    to: LatLon,
    convoy: &Convoy,
    o: &RoutingOptions,
    label: &str,
) -> Result<AccessPlan> {
    let cell = o.access_cell_m.max(2.0);
    let frame = LocalFrame::new(from);
    let (bx, by) = frame.to_xy(&to);
    let margin = o.access_margin_m;
    let (x0, y0) = (bx.min(0.0) - margin, by.min(0.0) - margin);
    let (x1, y1) = (bx.max(0.0) + margin, by.max(0.0) + margin);
    let extent = (x1 - x0).max(y1 - y0);
    if extent > o.access_max_extent_m {
        return Err(Error::invalid(format!(
            "точка за {:.1} км від дороги — задалеко для під'їзду поза дорогою (ліміт {:.1} км); перевірте координати",
            from.haversine_m(&to) / 1000.0,
            (o.access_max_extent_m - 2.0 * margin) / 1000.0
        )));
    }
    let nx = ((x1 - x0) / cell).ceil() as usize + 1;
    let ny = ((y1 - y0) / cell).ceil() as usize + 1;
    let n = nx * ny;
    let xy = |i: usize| -> Pt { (x0 + (i % nx) as f64 * cell, y0 + (i / nx) as f64 * cell) };
    let pts: Vec<LatLon> = (0..n).map(|i| frame.to_latlon(xy(i).0, xy(i).1)).collect();
    let cells = terrain.cells(&pts)?;

    // вартість метра в клітинці; None — непрохідна (з причиною)
    let mut cost: Vec<Option<f64>> = Vec::with_capacity(n);
    let mut why: Vec<Option<String>> = Vec::with_capacity(n);
    let mut notes: Vec<Option<String>> = Vec::with_capacity(n);
    for c in &cells {
        match o.offroad.passability(c) {
            Passability::Blocked(r) => {
                cost.push(None);
                why.push(Some(r));
                notes.push(None);
            }
            Passability::Conditional { cost: k, note } => {
                cost.push(Some(k));
                why.push(None);
                notes.push(Some(note));
            }
        }
    }
    let block = |cost: &mut Vec<Option<f64>>, why: &mut Vec<Option<String>>, i: usize, r: &str| {
        if cost[i].is_some() {
            cost[i] = None;
            why[i] = Some(r.to_string());
        }
    };
    // рови, насипи, огорожі, болота з OSM
    let buf = o.obstacle_buffer_m.max(cell * 0.5);
    let r_cells = (buf / cell).ceil() as i64;
    for ob in &terrain.obstacles {
        for part in &ob.parts {
            let p: Vec<Pt> = part.iter().map(|q| frame.to_xy(q)).collect();
            if ob.area {
                let (mut ax0, mut ay0, mut ax1, mut ay1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                for q in &p {
                    ax0 = ax0.min(q.0);
                    ay0 = ay0.min(q.1);
                    ax1 = ax1.max(q.0);
                    ay1 = ay1.max(q.1);
                }
                if ax1 < x0 || ax0 > x1 || ay1 < y0 || ay0 > y1 {
                    continue;
                }
                for i in 0..n {
                    let c = xy(i);
                    if c.0 >= ax0 && c.0 <= ax1 && c.1 >= ay0 && c.1 <= ay1 && point_in_ring(c, &p)
                    {
                        block(&mut cost, &mut why, i, &ob.kind);
                    }
                }
            }
            // і лінії, і контури полігонів: крок уздовж відрізка, позначаємо клітинки з буфером
            for w in p.windows(2) {
                let d = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
                let steps = (d / (cell * 0.5)).ceil().max(1.0) as usize;
                for k in 0..=steps {
                    let t = k as f64 / steps as f64;
                    let q = (
                        w[0].0 + t * (w[1].0 - w[0].0),
                        w[0].1 + t * (w[1].1 - w[0].1),
                    );
                    let cx = ((q.0 - x0) / cell).round() as i64;
                    let cy = ((q.1 - y0) / cell).round() as i64;
                    for dy in -r_cells..=r_cells {
                        for dx in -r_cells..=r_cells {
                            let (gx, gy) = (cx + dx, cy + dy);
                            if gx < 0 || gy < 0 || gx >= nx as i64 || gy >= ny as i64 {
                                continue;
                            }
                            let i = gy as usize * nx + gx as usize;
                            let c = xy(i);
                            if (c.0 - q.0).hypot(c.1 - q.1) <= buf + cell * 0.5 {
                                block(&mut cost, &mut why, i, &ob.kind);
                            }
                        }
                    }
                }
            }
        }
    }
    // мінні та інші небезпечні зони: та сама політика, що й для доріг
    if !hazards.zones.is_empty() {
        for i in 0..n {
            if cost[i].is_none() {
                continue;
            }
            let p = pts[i];
            let h = hazards.evaluate_polyline(&[p, p]);
            if !h.blocked_by.is_empty() {
                block(&mut cost, &mut why, i, "небезпечна зона (офіційна карта)");
            } else if h.cost_factor > 1.0 {
                cost[i] = cost[i].map(|k| k * h.cost_factor);
            }
        }
    }
    let idx = |q: Pt| -> usize {
        let cx = (((q.0 - x0) / cell).round() as usize).min(nx - 1);
        let cy = (((q.1 - y0) / cell).round() as usize).min(ny - 1);
        cy * nx + cx
    };
    let (s, t) = (idx((0.0, 0.0)), idx((bx, by)));
    let mut warnings = Vec::new();
    // кінцева точка — сам майданчик: її клітинку не відкидаємо, але кажемо, що там за картою
    for (k, label) in [(s, "початок"), (t, "кінець")] {
        if let Some(r) = &why[k] {
            if r.starts_with("небезпечна зона") {
                return Err(Error::NotFound(format!(
                    "{label} під'їзду в небезпечній зоні з офіційної карти — туди не їхати"
                )));
            }
            warnings.push(format!(
                "{label} під'їзду за супутниковою картою: {r} — перевірте на місці"
            ));
            cost[k] = Some(o.offroad.built_cost);
        }
    }
    let elev: Option<Vec<Option<f64>>> = dem.map(|d| pts.iter().map(|p| d.elevation(p)).collect());
    let steep = |a: usize, b: usize, d: f64| -> bool {
        let Some(e) = &elev else { return false };
        match (e[a], e[b]) {
            (Some(ha), Some(hb)) => ((hb - ha) / d * 100.0).abs() > o.max_grade_pct,
            _ => false,
        }
    };

    // A*
    let target = xy(t);
    let h = |i: usize| {
        let c = xy(i);
        (c.0 - target.0).hypot(c.1 - target.1)
    };
    let mut g = vec![f64::INFINITY; n];
    let mut prev = vec![usize::MAX; n];
    let mut heap = BinaryHeap::new();
    g[s] = 0.0;
    heap.push(Node { f: h(s), i: s });
    let mut found = false;
    while let Some(Node { f, i }) = heap.pop() {
        if i == t {
            found = true;
            break;
        }
        if f - h(i) > g[i] + 1e-9 {
            continue;
        }
        let (cx, cy) = ((i % nx) as i64, (i / nx) as i64);
        for (dx, dy) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ] {
            let (gx, gy) = (cx + dx, cy + dy);
            if gx < 0 || gy < 0 || gx >= nx as i64 || gy >= ny as i64 {
                continue;
            }
            let j = gy as usize * nx + gx as usize;
            let (Some(ka), Some(kb)) = (cost[i], cost[j]) else {
                continue;
            };
            // по діагоналі не прослизаємо між двома непрохідними клітинками
            if dx != 0 && dy != 0 {
                let a = cy as usize * nx + gx as usize;
                let b = gy as usize * nx + cx as usize;
                if cost[a].is_none() && cost[b].is_none() {
                    continue;
                }
            }
            let d = if dx != 0 && dy != 0 {
                cell * std::f64::consts::SQRT_2
            } else {
                cell
            };
            if steep(i, j, d) {
                continue;
            }
            let ng = g[i] + d * (ka + kb) / 2.0;
            if ng < g[j] {
                g[j] = ng;
                prev[j] = i;
                heap.push(Node { f: ng + h(j), i: j });
            }
        }
    }
    if !found {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for r in why.iter().flatten() {
            *counts.entry(r.as_str()).or_default() += 1;
        }
        let mut top: Vec<(&str, usize)> = counts.into_iter().collect();
        top.sort_by_key(|t| std::cmp::Reverse(t.1));
        let list: Vec<String> = top
            .iter()
            .take(4)
            .map(|(k, v)| format!("{k} — {:.0}%", *v as f64 * 100.0 / n as f64))
            .collect();
        return Err(Error::NotFound(format!(
            "під'їзду поза дорогою за супутниковою картою немає: навколо {}",
            list.join(", ")
        )));
    }
    let mut chain = vec![t];
    while *chain.last().expect("непорожній") != s {
        chain.push(prev[*chain.last().expect("непорожній")]);
    }
    chain.reverse();
    let mut by_terrain: BTreeMap<String, f64> = BTreeMap::new();
    let mut conditions: Vec<String> = Vec::new();
    let mut length_m = 0.0;
    for w in chain.windows(2) {
        let (a, b) = (xy(w[0]), xy(w[1]));
        let d = (b.0 - a.0).hypot(b.1 - a.1);
        length_m += d;
        let label = cells[w[1]]
            .class
            .map(|c| c.label_uk().to_string())
            .unwrap_or_else(|| "невідомо".into());
        *by_terrain.entry(label).or_default() += d;
        if let Some(nt) = &notes[w[1]] {
            if !conditions.contains(nt) {
                conditions.push(nt.clone());
            }
        }
    }
    // лише точки зламу
    let mut poly = vec![from];
    for k in 1..chain.len().saturating_sub(1) {
        let (a, b, c) = (xy(chain[k - 1]), xy(chain[k]), xy(chain[k + 1]));
        if (b.0 - a.0, b.1 - a.1) != (c.0 - b.0, c.1 - b.1) {
            poly.push(pts[chain[k]]);
        }
    }
    poly.push(to);
    if convoy.gross_mass_t > o.unpaved_max_mass_t {
        conditions.push(format!(
            "маса {:.0} т більша за {:.0} т: потрібні дорожні плити чи слані під колеса й оцінка несучої здатності ґрунту",
            convoy.gross_mass_t, o.unpaved_max_mass_t
        ));
    }
    conditions.push("письмова згода власника чи користувача земельних ділянок".into());
    if !terrain.obstacles.is_empty() {
        warnings.push(format!(
            "Враховано {} ровів, насипів, струмків, огорож і боліт (OpenStreetMap чи власні позначки); непозначених на карті система не знає",
            terrain.obstacles.len()
        ));
    } else {
        warnings.push("Рови, канави й насипи з OpenStreetMap не завантажено (terrain.geojson): на супутниковій карті 10 м їх не видно".into());
    }
    if dem.is_none() {
        warnings.push("Рельєф не завантажено: ухили під'їзду не перевірено".into());
    }
    warnings.extend(LIMITS_UK.iter().map(|s| s.to_string()));
    warnings.push(MINE_DISCLAIMER.to_string());
    let mut attribution = terrain.attribution();
    if dem.is_some_and(|d| d.is_surface_model()) {
        attribution.push(ot_maps::attribution::COPERNICUS_DEM.to_string());
    }
    for v in by_terrain.values_mut() {
        *v = v.round();
    }
    Ok(AccessPlan {
        label: label.to_string(),
        from,
        to,
        polyline: poly,
        length_m,
        by_terrain,
        conditions,
        warnings,
        attribution,
    })
}
