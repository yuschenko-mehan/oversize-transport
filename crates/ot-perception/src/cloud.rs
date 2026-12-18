//! Хмара точок у локальній системі координат лідара/транспорту (метри, z вгору).

use ot_core::{Error, Result};
use std::io::{BufRead, Write};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub intensity: f32,
}

#[derive(Clone, Debug, Default)]
pub struct PointCloud {
    pub points: Vec<Point>,
}

impl PointCloud {
    pub fn len(&self) -> usize {
        self.points.len()
    }
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// (min_x, min_y, max_x, max_y)
    pub fn bounds_xy(&self) -> Option<(f64, f64, f64, f64)> {
        let mut it = self.points.iter();
        let p = it.next()?;
        let mut b = (p.x, p.y, p.x, p.y);
        for p in it {
            b.0 = b.0.min(p.x);
            b.1 = b.1.min(p.y);
            b.2 = b.2.max(p.x);
            b.3 = b.3.max(p.y);
        }
        Some(b)
    }

    /// Текстовий формат: рядок `x y z [intensity]`, роздільники — пробіли, коми або табуляції.
    /// Рядки з `#` пропускаються. Підходить для експорту з CloudCompare, PDAL (`writers.text`).
    pub fn load_xyz(path: &Path) -> Result<Self> {
        let f = std::fs::File::open(path)?;
        let mut points = Vec::new();
        for (n, line) in std::io::BufReader::new(f).lines().enumerate() {
            let line = line?;
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') || t.starts_with("//") {
                continue;
            }
            let vals: Vec<f64> = t
                .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                .filter(|s| !s.is_empty())
                .map(|s| s.parse::<f64>())
                .collect::<std::result::Result<_, _>>()
                .map_err(|_| Error::invalid(format!("{}:{}: не число", path.display(), n + 1)))?;
            if vals.len() < 3 {
                return Err(Error::invalid(format!(
                    "{}:{}: потрібно щонайменше x y z",
                    path.display(),
                    n + 1
                )));
            }
            points.push(Point {
                x: vals[0],
                y: vals[1],
                z: vals[2],
                intensity: vals.get(3).copied().unwrap_or(0.0) as f32,
            });
        }
        Ok(Self { points })
    }

    pub fn save_xyz(&self, path: &Path) -> Result<()> {
        let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
        writeln!(w, "# x y z intensity")?;
        for p in &self.points {
            writeln!(w, "{:.3} {:.3} {:.3} {:.1}", p.x, p.y, p.z, p.intensity)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("ot-cloud-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("c.xyz");
        let c = PointCloud {
            points: vec![
                Point {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0,
                    intensity: 7.0,
                },
                Point {
                    x: -1.0,
                    y: 0.5,
                    z: 0.25,
                    intensity: 0.0,
                },
            ],
        };
        c.save_xyz(&p).unwrap();
        let d = PointCloud::load_xyz(&p).unwrap();
        assert_eq!(d.len(), 2);
        assert!((d.points[1].z - 0.25).abs() < 1e-9);
        std::fs::write(&p, "1 2\n").unwrap();
        assert!(PointCloud::load_xyz(&p).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
