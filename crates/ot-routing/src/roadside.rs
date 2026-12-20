//! Що обабіч і над дорогою за супутниковою картою: вода й болота біля узбіччя, заплави, ліс впритул,
//! крони над дорогою, ґрунтовки через поле. Рахується для всіх ребер графа одразу: точки групуються
//! за плитками растрів, тому кожна плитка розпаковується один раз.

use ot_core::{LatLon, LocalFrame, Result};
use ot_maps::terrain::{LandClass, OffroadPolicy};
use ot_maps::{RoadNetwork, Terrain};

/// Частки довжини ребра (0…1), метри й перше місце кожної ознаки. На довгому ребрі важливі й метри:
/// 150 м болота на 10-кілометровому відрізку — мала частка, але реальне м'яке узбіччя.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roadside {
    /// На осі дороги клас «ліс»: на 10 м це означає, що крони змикаються над дорогою.
    pub canopy: f32,
    /// На осі дороги вода чи болото.
    pub centre_wet: f32,
    /// Вісь дороги бувала під водою (JRC): паводок, заплава.
    pub centre_flood: f32,
    /// Обабіч дороги (за узбіччям) вода, болото чи заплава.
    pub side_wet: f32,
    /// Ліс з обох боків упритул.
    pub forest_both: f32,
    /// Поле чи луки на осі дороги (польова дорога).
    pub field: f32,
    /// Перезволожено за NDMI (якщо шар вологості завантажено).
    pub ndmi_wet: f32,
    /// Скільки точок узято (0 — немає даних покриву).
    pub samples: u32,
    pub canopy_m: f32,
    pub centre_wet_m: f32,
    pub centre_flood_m: f32,
    pub side_wet_m: f32,
    pub forest_both_m: f32,
    /// Де вперше трапилися крони над дорогою.
    pub canopy_at: Option<LatLon>,
    /// Метри, де на дорозі чи обабіч свіжий знімок показав зміну після 2021 року.
    pub changed_m: f32,
    /// Перша така зміна: місце й що саме.
    pub changed_at: Option<(LatLon, ot_maps::terrain::ChangeInfo)>,
}

/// Крок уздовж дороги, м.
const STEP_M: f64 = 30.0;
/// Скільки точок брати за раз (обмежує пам'ять на великих областях).
const BATCH: usize = 1 << 21;

/// Оцінка обабіч дороги для кожного ребра. `side_offset_m` — від осі до місця за узбіччям.
pub fn analyze(
    terrain: &Terrain,
    roads: &RoadNetwork,
    side_offset_m: f64,
    policy: &OffroadPolicy,
) -> Result<Vec<Roadside>> {
    let mut out = vec![Roadside::default(); roads.edges.len()];
    // для кожної точки: (ребро, центр, ліво, право)
    let mut pts: Vec<LatLon> = Vec::new();
    let mut owner: Vec<(usize, f32)> = Vec::new();
    let flush = |pts: &mut Vec<LatLon>,
                 owner: &mut Vec<(usize, f32)>,
                 out: &mut [Roadside]|
     -> Result<()> {
        if pts.is_empty() {
            return Ok(());
        }
        let cells = terrain.cells(pts)?;
        for (k, tri) in cells.chunks(3).enumerate() {
            let (e, step) = owner[k];
            let at = pts[3 * k];
            let (c, l, r) = (&tri[0], &tri[1], &tri[2]);
            let Some(cc) = c.class else { continue };
            let o = &mut out[e];
            o.samples += 1;
            let wet = |x: &ot_maps::TerrainCell| {
                x.class.is_some_and(|k| k.is_wet())
                    || x.water.flood_prone(policy.flood_occurrence_pct)
            };
            let tree = cc == LandClass::Tree;
            if tree && o.canopy_at.is_none() {
                o.canopy_at = Some(at);
            }
            let flags = [
                tree,
                cc.is_wet(),
                c.water.flood_prone(policy.flood_occurrence_pct),
                wet(l) || wet(r),
                l.class == Some(LandClass::Tree) && r.class == Some(LandClass::Tree),
            ];
            let f = |b: bool| b as u8 as f32;
            o.canopy += f(flags[0]);
            o.centre_wet += f(flags[1]);
            o.centre_flood += f(flags[2]);
            o.side_wet += f(flags[3]);
            o.forest_both += f(flags[4]);
            o.canopy_m += f(flags[0]) * step;
            o.centre_wet_m += f(flags[1]) * step;
            o.centre_flood_m += f(flags[2]) * step;
            o.side_wet_m += f(flags[3]) * step;
            o.forest_both_m += f(flags[4]) * step;
            let changed = [c, l, r]
                .iter()
                .find_map(|x| x.change.as_ref().filter(|ch| ch.kind.is_change()));
            if let Some(ch) = changed {
                o.changed_m += step;
                if o.changed_at.is_none() {
                    o.changed_at = Some((at, ch.clone()));
                }
            }
            o.field += matches!(cc, LandClass::Crop | LandClass::Grass) as u8 as f32;
            o.ndmi_wet += c.ndmi.is_some_and(|n| n >= policy.wet_ndmi) as u8 as f32;
        }
        pts.clear();
        owner.clear();
        Ok(())
    };
    for (ei, e) in roads.edges.iter().enumerate() {
        let frame = LocalFrame::new(e.geometry[0]);
        let g: Vec<(f64, f64)> = e.geometry.iter().map(|p| frame.to_xy(p)).collect();
        for w in g.windows(2) {
            let (dx, dy) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
            let d = dx.hypot(dy);
            if d < 1.0 {
                continue;
            }
            let (nx, ny) = (-dy / d, dx / d);
            let k = (d / STEP_M).ceil().max(1.0) as usize;
            for s in 0..k {
                let t = (s as f64 + 0.5) / k as f64;
                let (x, y) = (w[0].0 + t * dx, w[0].1 + t * dy);
                pts.push(frame.to_latlon(x, y));
                pts.push(frame.to_latlon(x + nx * side_offset_m, y + ny * side_offset_m));
                pts.push(frame.to_latlon(x - nx * side_offset_m, y - ny * side_offset_m));
                owner.push((ei, (d / k as f64) as f32));
            }
        }
        if pts.len() >= BATCH {
            flush(&mut pts, &mut owner, &mut out)?;
        }
    }
    flush(&mut pts, &mut owner, &mut out)?;
    for o in &mut out {
        if o.samples > 0 {
            let n = o.samples as f32;
            o.canopy /= n;
            o.centre_wet /= n;
            o.centre_flood /= n;
            o.side_wet /= n;
            o.forest_both /= n;
            o.field /= n;
            o.ndmi_wet /= n;
        }
    }
    Ok(out)
}
