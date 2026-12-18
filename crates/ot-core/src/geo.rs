//! Геометрія: координати WGS-84, локальна площина в метрах, перевірки полігонів.

use serde::{Deserialize, Serialize};

const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// Широта/довгота в градусах (WGS-84).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}

impl LatLon {
    pub const fn new(lat: f64, lon: f64) -> Self {
        Self { lat, lon }
    }

    /// Відстань по великому колу, метри.
    pub fn haversine_m(&self, other: &LatLon) -> f64 {
        let (p1, p2) = (self.lat.to_radians(), other.lat.to_radians());
        let dp = p2 - p1;
        let dl = (other.lon - self.lon).to_radians();
        let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
        2.0 * EARTH_RADIUS_M * a.sqrt().asin()
    }

    /// Розбір рядка "50.45,30.52".
    pub fn parse(s: &str) -> crate::Result<Self> {
        let mut it = s.split(',').map(|p| p.trim().parse::<f64>());
        match (it.next(), it.next(), it.next()) {
            (Some(Ok(lat)), Some(Ok(lon)), None)
                if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) =>
            {
                Ok(Self { lat, lon })
            }
            _ => Err(crate::Error::invalid(format!(
                "очікую координати у вигляді 'широта,довгота', отримано '{s}'"
            ))),
        }
    }
}

/// Локальна дотична площина (рівнопроміжна проєкція) навколо початку координат.
/// Похибка мала на відстанях до ~100 км, чого достатньо для маршруту в межах області.
#[derive(Clone, Copy, Debug)]
pub struct LocalFrame {
    pub origin: LatLon,
    m_per_deg_lat: f64,
    m_per_deg_lon: f64,
}

impl LocalFrame {
    pub fn new(origin: LatLon) -> Self {
        let m_per_deg_lat = EARTH_RADIUS_M.to_radians();
        let m_per_deg_lon = m_per_deg_lat * origin.lat.to_radians().cos();
        Self {
            origin,
            m_per_deg_lat,
            m_per_deg_lon,
        }
    }

    /// (x на схід, y на північ) у метрах.
    pub fn to_xy(&self, p: &LatLon) -> (f64, f64) {
        (
            (p.lon - self.origin.lon) * self.m_per_deg_lon,
            (p.lat - self.origin.lat) * self.m_per_deg_lat,
        )
    }

    pub fn to_latlon(&self, x: f64, y: f64) -> LatLon {
        LatLon::new(
            self.origin.lat + y / self.m_per_deg_lat,
            self.origin.lon + x / self.m_per_deg_lon,
        )
    }
}

pub type Pt = (f64, f64);

/// Чи лежить точка всередині кільця (алгоритм парності перетинів).
pub fn point_in_ring(p: Pt, ring: &[Pt]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = ring[i];
        let (xj, yj) = ring[j];
        if ((yi > p.1) != (yj > p.1)) && (p.0 < (xj - xi) * (p.1 - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn cross(o: Pt, a: Pt, b: Pt) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

fn on_segment(a: Pt, b: Pt, p: Pt) -> bool {
    p.0 >= a.0.min(b.0) - 1e-12
        && p.0 <= a.0.max(b.0) + 1e-12
        && p.1 >= a.1.min(b.1) - 1e-12
        && p.1 <= a.1.max(b.1) + 1e-12
}

/// Чи перетинаються відрізки AB і CD (включно з дотиком).
pub fn segments_intersect(a: Pt, b: Pt, c: Pt, d: Pt) -> bool {
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return true;
    }
    (d1 == 0.0 && on_segment(c, d, a))
        || (d2 == 0.0 && on_segment(c, d, b))
        || (d3 == 0.0 && on_segment(a, b, c))
        || (d4 == 0.0 && on_segment(a, b, d))
}

/// Відстань від точки до відрізка, метри.
pub fn point_segment_distance(p: Pt, a: Pt, b: Pt) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

/// Найменша відстань від відрізка AB до полігона (0, якщо відрізок торкається або всередині).
pub fn segment_ring_distance(a: Pt, b: Pt, ring: &[Pt]) -> f64 {
    if point_in_ring(a, ring) || point_in_ring(b, ring) {
        return 0.0;
    }
    let n = ring.len();
    let mut best = f64::INFINITY;
    for i in 0..n {
        let c = ring[i];
        let d = ring[(i + 1) % n];
        if segments_intersect(a, b, c, d) {
            return 0.0;
        }
        best = best
            .min(point_segment_distance(a, c, d))
            .min(point_segment_distance(b, c, d))
            .min(point_segment_distance(c, a, b))
            .min(point_segment_distance(d, a, b));
    }
    best
}

/// Довжина ламаної в метрах.
pub fn polyline_length_m(pts: &[LatLon]) -> f64 {
    pts.windows(2).map(|w| w[0].haversine_m(&w[1])).sum()
}

/// Кут повороту між напрямками a->b і b->c, градуси (0 = прямо, 180 = розворот).
pub fn deflection_deg(a: Pt, b: Pt, c: Pt) -> f64 {
    let h1 = (b.1 - a.1).atan2(b.0 - a.0);
    let h2 = (c.1 - b.1).atan2(c.0 - b.0);
    let mut d = (h2 - h1).to_degrees().abs();
    if d > 180.0 {
        d = 360.0 - d;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haversine_kyiv_bila_tserkva() {
        let kyiv = LatLon::new(50.4501, 30.5234);
        let bc = LatLon::new(49.7968, 30.1311);
        let d = kyiv.haversine_m(&bc);
        assert!((d - 78_500.0).abs() < 2_000.0, "{d}");
    }

    #[test]
    fn local_frame_roundtrip() {
        let f = LocalFrame::new(LatLon::new(50.45, 30.52));
        let p = LatLon::new(50.47, 30.55);
        let (x, y) = f.to_xy(&p);
        let q = f.to_latlon(x, y);
        assert!((p.lat - q.lat).abs() < 1e-9 && (p.lon - q.lon).abs() < 1e-9);
        assert!((y - 2224.0).abs() < 5.0);
    }

    #[test]
    fn polygon_checks() {
        let sq = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(point_in_ring((5.0, 5.0), &sq));
        assert!(!point_in_ring((15.0, 5.0), &sq));
        assert_eq!(segment_ring_distance((-5.0, 5.0), (15.0, 5.0), &sq), 0.0);
        let d = segment_ring_distance((20.0, 0.0), (20.0, 10.0), &sq);
        assert!((d - 10.0).abs() < 1e-9);
    }

    #[test]
    fn parse_latlon() {
        assert!(LatLon::parse("50.45, 30.52").is_ok());
        assert!(LatLon::parse("abc").is_err());
        assert!(LatLon::parse("95,30").is_err());
    }

    #[test]
    fn deflection() {
        assert!((deflection_deg((0., 0.), (1., 0.), (2., 0.))).abs() < 1e-9);
        assert!((deflection_deg((0., 0.), (1., 0.), (1., 1.)) - 90.0).abs() < 1e-9);
    }
}
