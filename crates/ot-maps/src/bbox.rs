//! Прямокутна ділянка в градусах WGS84.

use ot_core::{Error, LatLon, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BBox {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

impl BBox {
    /// Київська область разом з Києвом, з невеликим запасом.
    pub const KYIV_OBLAST: BBox = BBox {
        south: 49.15,
        west: 29.20,
        north: 51.60,
        east: 32.25,
    };

    /// "південь,захід,північ,схід" (як у Overpass), наприклад "49.15,29.2,51.6,32.25".
    pub fn parse(s: &str) -> Result<Self> {
        let v: Vec<f64> = s
            .split(',')
            .map(|x| x.trim().parse::<f64>())
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| Error::invalid(format!("межі «{s}»: очікую 4 числа через кому")))?;
        let [south, west, north, east] = v[..] else {
            return Err(Error::invalid(format!(
                "межі «{s}»: потрібно південь,захід,північ,схід"
            )));
        };
        let b = BBox {
            south,
            west,
            north,
            east,
        };
        if !(south < north && west < east && (-90.0..=90.0).contains(&south) && north <= 90.0) {
            return Err(Error::invalid(format!("межі «{s}» неправильні")));
        }
        Ok(b)
    }

    /// Іменовані ділянки або явні межі.
    pub fn named_or_parse(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "kyiv" | "kyiv-oblast" | "київщина" | "київська" => {
                Ok(Self::KYIV_OBLAST)
            }
            _ => Self::parse(s),
        }
    }

    pub fn around(points: &[LatLon], margin_deg: f64) -> Option<Self> {
        let first = points.first()?;
        let mut b = BBox {
            south: first.lat,
            west: first.lon,
            north: first.lat,
            east: first.lon,
        };
        for p in points {
            b.south = b.south.min(p.lat);
            b.north = b.north.max(p.lat);
            b.west = b.west.min(p.lon);
            b.east = b.east.max(p.lon);
        }
        Some(b.expand(margin_deg))
    }

    pub fn expand(&self, d: f64) -> Self {
        BBox {
            south: self.south - d,
            west: self.west - d,
            north: self.north + d,
            east: self.east + d,
        }
    }

    pub fn contains(&self, p: &LatLon) -> bool {
        p.lat >= self.south && p.lat <= self.north && p.lon >= self.west && p.lon <= self.east
    }

    pub fn intersects(&self, o: &BBox) -> bool {
        self.south <= o.north && o.south <= self.north && self.west <= o.east && o.west <= self.east
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_ops() {
        let b = BBox::parse("49.15, 29.2, 51.6, 32.25").unwrap();
        assert_eq!(b, BBox::KYIV_OBLAST);
        assert_eq!(BBox::named_or_parse("kyiv").unwrap(), b);
        assert!(BBox::parse("1,2,3").is_err());
        assert!(BBox::parse("51,29,49,32").is_err());
        assert!(b.contains(&LatLon::new(50.45, 30.52)));
        assert!(!b.contains(&LatLon::new(48.0, 30.0)));
        let a = BBox::around(&[LatLon::new(50.0, 30.0), LatLon::new(50.5, 30.4)], 0.1).unwrap();
        assert!((a.south - 49.9).abs() < 1e-9 && (a.east - 30.5).abs() < 1e-9);
        assert!(a.intersects(&b));
    }
}
