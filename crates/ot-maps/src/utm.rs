//! Поперечна проєкція Меркатора UTM на еліпсоїді WGS84 (EPSG:326xx — північ, 327xx — південь).
//!
//! Знімки Sentinel-2 лежать у метрах UTM, а система рахує в градусах. Формули Крюгера (ряди до n⁴)
//! дають точність до міліметрів у межах зони; цього з запасом досить для клітинок 10–20 м.

use ot_core::LatLon;

const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;
const K0: f64 = 0.9996;
const E0: f64 = 500_000.0;
const N0_SOUTH: f64 = 10_000_000.0;

/// Зона UTM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Utm {
    pub zone: u8,
    pub north: bool,
}

struct Consts {
    a_hat: f64,
    alpha: [f64; 4],
    beta: [f64; 4],
    n: f64,
}

fn consts() -> Consts {
    let n = F / (2.0 - F);
    let (n2, n3, n4) = (n * n, n * n * n, n * n * n * n);
    Consts {
        a_hat: A / (1.0 + n) * (1.0 + n2 / 4.0 + n4 / 64.0),
        alpha: [
            n / 2.0 - 2.0 * n2 / 3.0 + 5.0 * n3 / 16.0 + 41.0 * n4 / 180.0,
            13.0 * n2 / 48.0 - 3.0 * n3 / 5.0 + 557.0 * n4 / 1440.0,
            61.0 * n3 / 240.0 - 103.0 * n4 / 140.0,
            49_561.0 * n4 / 161_280.0,
        ],
        beta: [
            n / 2.0 - 2.0 * n2 / 3.0 + 37.0 * n3 / 96.0 - n4 / 360.0,
            n2 / 48.0 + n3 / 15.0 - 437.0 * n4 / 1440.0,
            17.0 * n3 / 480.0 - 37.0 * n4 / 840.0,
            4397.0 * n4 / 161_280.0,
        ],
        n,
    }
}

impl Utm {
    /// З коду EPSG: 32601–32660 (північ), 32701–32760 (південь).
    pub fn from_epsg(code: u32) -> Option<Self> {
        match code {
            32601..=32660 => Some(Self {
                zone: (code - 32600) as u8,
                north: true,
            }),
            32701..=32760 => Some(Self {
                zone: (code - 32700) as u8,
                north: false,
            }),
            _ => None,
        }
    }

    pub fn epsg(&self) -> u32 {
        if self.north {
            32600 + self.zone as u32
        } else {
            32700 + self.zone as u32
        }
    }

    /// Зона за довготою (без норвезьких винятків — для України не потрібні).
    pub fn for_point(p: &LatLon) -> Self {
        let zone = (((p.lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
        Self {
            zone: zone as u8,
            north: p.lat >= 0.0,
        }
    }

    fn central_meridian(&self) -> f64 {
        (self.zone as f64 - 1.0) * 6.0 - 180.0 + 3.0
    }

    /// Градуси → метри (схід, північ).
    pub fn forward(&self, p: &LatLon) -> (f64, f64) {
        let c = consts();
        let phi = p.lat.to_radians();
        let lam = (p.lon - self.central_meridian()).to_radians();
        let e = (4.0 * c.n).sqrt() / (1.0 + c.n);
        let t = (phi.sin().atanh() - e * (e * phi.sin()).atanh()).sinh();
        let xi = t.atan2(lam.cos());
        let eta = (lam.sin() / (1.0 + t * t).sqrt()).atanh();
        let (mut x, mut y) = (eta, xi);
        for (j, a) in c.alpha.iter().enumerate() {
            let k = 2.0 * (j as f64 + 1.0);
            x += a * (k * xi).cos() * (k * eta).sinh();
            y += a * (k * xi).sin() * (k * eta).cosh();
        }
        let east = E0 + K0 * c.a_hat * x;
        let mut north = K0 * c.a_hat * y;
        if !self.north {
            north += N0_SOUTH;
        }
        (east, north)
    }

    /// Метри → градуси.
    pub fn inverse(&self, east: f64, north: f64) -> LatLon {
        let c = consts();
        let n_ = if self.north { north } else { north - N0_SOUTH };
        let xi = n_ / (K0 * c.a_hat);
        let eta = (east - E0) / (K0 * c.a_hat);
        let (mut xp, mut ep) = (xi, eta);
        for (j, b) in c.beta.iter().enumerate() {
            let k = 2.0 * (j as f64 + 1.0);
            xp -= b * (k * xi).sin() * (k * eta).cosh();
            ep -= b * (k * xi).cos() * (k * eta).sinh();
        }
        let chi = (xp.sin() / ep.cosh()).asin();
        // широта з конформної широти ітераціями
        let e = (4.0 * c.n).sqrt() / (1.0 + c.n);
        // tan(π/4 + χ/2) = tan(π/4 + φ/2)·((1 − e·sinφ)/(1 + e·sinφ))^(e/2)
        let target = (std::f64::consts::FRAC_PI_4 + chi / 2.0).tan();
        let mut phi = chi;
        for _ in 0..10 {
            let s = phi.sin();
            let k = ((1.0 + e * s) / (1.0 - e * s)).powf(e / 2.0);
            phi = 2.0 * (target * k).atan() - std::f64::consts::FRAC_PI_2;
        }
        let lam = ep.sinh().atan2(xp.cos());
        LatLon::new(phi.to_degrees(), self.central_meridian() + lam.to_degrees())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentinel_tile_corners() {
        // тайл Sentinel-2 36UUA: початок (300000, 5600040), 5490 × 20 м; межі з його опису STAC
        let z = Utm::from_epsg(32636).unwrap();
        // UTM-рамка в градусах: найпівденніша точка — південно-західний кут, найпівнічніша — північно-східний,
        // найзахідніша — північно-західний, найсхідніша — південно-східний (меридіани сходяться до полюса)
        let sw = z.inverse(300_000.0, 5_490_240.0);
        let ne = z.inverse(409_800.0, 5_600_040.0);
        let nw = z.inverse(300_000.0, 5_600_040.0);
        let se = z.inverse(409_800.0, 5_490_240.0);
        // опис STAC тайла округлено до ~1 м
        let tol = 2e-5;
        assert!((sw.lat - 49.531_741).abs() < tol, "{sw:?}");
        assert!((ne.lat - 50.545_324).abs() < tol, "{ne:?}");
        assert!((nw.lon - 30.178_682).abs() < tol, "{nw:?}");
        assert!((se.lon - 31.752_769).abs() < tol, "{se:?}");
    }

    #[test]
    fn roundtrip_and_meridian() {
        let z = Utm::for_point(&LatLon::new(50.45, 30.52));
        assert_eq!(z.epsg(), 32636);
        for (la, lo) in [(50.45, 30.5234), (49.2, 29.3), (51.6, 32.25), (45.0, 33.0)] {
            let p = LatLon::new(la, lo);
            let (e, n) = z.forward(&p);
            let q = z.inverse(e, n);
            assert!(
                (q.lat - la).abs() < 1e-9 && (q.lon - lo).abs() < 1e-9,
                "{q:?}"
            );
        }
        let (e, _) = z.forward(&LatLon::new(50.0, 33.0));
        assert!((e - 500_000.0).abs() < 1e-6);
        let s = Utm::from_epsg(32736).unwrap();
        let (_, n) = s.forward(&LatLon::new(-10.0, 33.0));
        assert!(n > 8_800_000.0 && n < 10_000_000.0);
        assert!(Utm::from_epsg(4326).is_none());
    }
}
