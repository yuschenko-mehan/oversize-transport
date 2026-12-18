//! Факти про перевезення, на які посилаються умови правил.

use ot_core::Convoy;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default)]
pub struct Facts {
    numeric: BTreeMap<String, f64>,
    flags: BTreeSet<String>,
}

impl Facts {
    pub fn set(&mut self, k: &str, v: f64) {
        self.numeric.insert(k.to_string(), v);
    }
    pub fn set_flag(&mut self, k: &str, on: bool) {
        if on {
            self.flags.insert(k.to_string());
        } else {
            self.flags.remove(k);
        }
    }
    pub fn num(&self, k: &str) -> Option<f64> {
        self.numeric.get(k).copied()
    }
    pub fn flag(&self, k: &str) -> bool {
        self.flags.contains(k)
    }
    pub fn flags(&self) -> impl Iterator<Item = &String> {
        self.flags.iter()
    }

    /// Факти з автопоїзда.
    pub fn from_convoy(c: &Convoy) -> Self {
        let mut f = Facts::default();
        f.set("width_m", c.width_m);
        f.set("height_m", c.height_m);
        f.set("length_m", c.length_m);
        f.set("gross_mass_t", c.gross_mass_t);
        f.set("max_axle_t", c.max_axle_load_t());
        f.set("rear_overhang_m", c.rear_overhang_m);
        f.set("front_overhang_m", c.front_overhang_m);
        f
    }

    /// Додає факти про маршрут.
    pub fn with_route(mut self, r: &RouteFacts) -> Self {
        self.set("regions", r.regions.len() as f64);
        self.set_flag("crosses_regions", r.regions.len() > 1);
        self.set_flag("rail_crossing", r.rail_crossings > 0);
        self.set_flag("bridge", r.bridges > 0);
        self.set_flag("power_line", r.power_lines > 0);
        self.set_flag("near_mine_zone", r.near_mine_zone);
        self.set_flag("urban", r.urban);
        self
    }
}

/// Що відомо про маршрут (з планувальника або від користувача).
#[derive(Clone, Debug, Default)]
pub struct RouteFacts {
    pub regions: Vec<String>,
    pub rail_crossings: usize,
    pub bridges: usize,
    pub power_lines: usize,
    pub near_mine_zone: bool,
    pub urban: bool,
}
