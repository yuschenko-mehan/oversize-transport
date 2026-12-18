//! Кадри камери: читання PPM, класичний аналіз без нейромережі.

use crate::infer::InferenceBackend;
use ot_core::{Error, Result};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl RgbImage {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![0; width * height * 3],
        }
    }
    pub fn px(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let i = (y * self.width + x) * 3;
        (self.data[i], self.data[i + 1], self.data[i + 2])
    }
    pub fn set(&mut self, x: usize, y: usize, c: (u8, u8, u8)) {
        let i = (y * self.width + x) * 3;
        self.data[i] = c.0;
        self.data[i + 1] = c.1;
        self.data[i + 2] = c.2;
    }

    /// Двійковий PPM (P6), 8 біт. Будь-який кадр можна перетворити: `ffmpeg -i in.jpg out.ppm`.
    pub fn load_ppm(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::parse_ppm(&bytes)
    }

    pub fn parse_ppm(bytes: &[u8]) -> Result<Self> {
        let mut fields = Vec::new();
        let mut i = 0;
        while fields.len() < 4 && i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'#' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            let s = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            fields.push(String::from_utf8_lossy(&bytes[s..i]).to_string());
        }
        if fields.len() < 4 || fields[0] != "P6" {
            return Err(Error::invalid("очікую двійковий PPM (P6)"));
        }
        let w: usize = fields[1]
            .parse()
            .map_err(|_| Error::invalid("ширина PPM"))?;
        let h: usize = fields[2]
            .parse()
            .map_err(|_| Error::invalid("висота PPM"))?;
        if fields[3] != "255" {
            return Err(Error::invalid("підтримується лише 8-бітний PPM"));
        }
        let start = i + 1;
        let need = w * h * 3;
        if bytes.len() < start + need {
            return Err(Error::invalid("PPM обрізаний"));
        }
        Ok(Self {
            width: w,
            height: h,
            data: bytes[start..start + need].to_vec(),
        })
    }

    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend_from_slice(&self.data);
        out
    }
}

/// Результат аналізу кадру.
#[derive(Clone, Debug, Default, Serialize)]
pub struct FrameAnalysis {
    pub analyzer: String,
    pub vegetation_fraction: f64,
    pub sky_fraction: f64,
    pub road_fraction: f64,
    pub bare_soil_fraction: f64,
    pub edge_density: f64,
    /// Чи видно дорогу перед машиною (нижня центральна частина кадру).
    pub road_ahead: bool,
    pub notes: Vec<String>,
}

pub trait FrameAnalyzer {
    fn analyze(&self, img: &RgbImage) -> Result<FrameAnalysis>;
}

/// Класичний аналіз за кольором і контрастом — працює без моделі.
#[derive(Clone, Debug, Default)]
pub struct ClassicFrameAnalyzer;

impl FrameAnalyzer for ClassicFrameAnalyzer {
    fn analyze(&self, img: &RgbImage) -> Result<FrameAnalysis> {
        if img.width < 3 || img.height < 3 {
            return Err(Error::invalid("кадр замалий"));
        }
        let (w, h) = (img.width, img.height);
        let total = (w * h) as f64;
        let (mut veg, mut sky, mut road, mut soil, mut edges) =
            (0usize, 0usize, 0usize, 0usize, 0usize);
        let (mut ahead_road, mut ahead_total) = (0usize, 0usize);
        let gray = |x: usize, y: usize| {
            let (r, g, b) = img.px(x, y);
            0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64
        };
        for y in 0..h {
            for x in 0..w {
                let (r, g, b) = img.px(x, y);
                let (r, g, b) = (r as i32, g as i32, b as i32);
                let exg = 2 * g - r - b;
                let mx = r.max(g).max(b);
                let mn = r.min(g).min(b);
                let is_veg = exg > 25;
                let is_sky = y < h / 2 && b > r + 15 && b > 110;
                let is_road = !is_veg && !is_sky && mx - mn < 25 && (50..210).contains(&mx);
                let is_soil = !is_veg && !is_road && r > g && g > b && r - b > 30;
                veg += is_veg as usize;
                sky += is_sky as usize;
                road += is_road as usize;
                soil += is_soil as usize;
                if y > h * 2 / 3 && x > w / 3 && x < 2 * w / 3 {
                    ahead_total += 1;
                    ahead_road += is_road as usize;
                }
                if x > 0 && y > 0 && x < w - 1 && y < h - 1 {
                    let gx = gray(x + 1, y) - gray(x - 1, y);
                    let gy = gray(x, y + 1) - gray(x, y - 1);
                    if (gx * gx + gy * gy).sqrt() > 60.0 {
                        edges += 1;
                    }
                }
            }
        }
        let mut a = FrameAnalysis {
            analyzer: "класичний (колір і контраст)".into(),
            vegetation_fraction: veg as f64 / total,
            sky_fraction: sky as f64 / total,
            road_fraction: road as f64 / total,
            bare_soil_fraction: soil as f64 / total,
            edge_density: edges as f64 / total,
            road_ahead: ahead_total > 0 && ahead_road as f64 / ahead_total as f64 > 0.5,
            notes: Vec::new(),
        };
        if a.vegetation_fraction > 0.35 {
            a.notes
                .push("багато рослинності в кадрі — можливий ліс чи лісосмуга".into());
        }
        if !a.road_ahead {
            a.notes.push("дорогу перед машиною в кадрі не видно".into());
        }
        if a.bare_soil_fraction > 0.15 {
            a.notes.push(
                "помітна оголена земля — можливі насипи, окопи чи свіжі земляні роботи".into(),
            );
        }
        Ok(a)
    }
}

/// Аналіз кадру моделлю сегментації. Модель повертає для кожного пікселя
/// ймовірності класів [vegetation, sky, road, soil, other].
pub struct ModelFrameAnalyzer<B: InferenceBackend> {
    pub backend: B,
}

impl<B: InferenceBackend> FrameAnalyzer for ModelFrameAnalyzer<B> {
    fn analyze(&self, img: &RgbImage) -> Result<FrameAnalysis> {
        let input: Vec<f32> = img.data.iter().map(|&v| v as f32 / 255.0).collect();
        let out = self.backend.infer(&input, &[1, img.height, img.width, 3])?;
        let n = img.width * img.height;
        if out.len() != n * 5 {
            return Err(Error::invalid(format!(
                "модель повернула {} значень, очікувалося {}",
                out.len(),
                n * 5
            )));
        }
        let mut counts = [0usize; 5];
        let (mut ahead_road, mut ahead_total) = (0usize, 0usize);
        for k in 0..n {
            let s = &out[k * 5..k * 5 + 5];
            let c = (0..5).max_by(|&a, &b| s[a].total_cmp(&s[b])).unwrap_or(4);
            counts[c] += 1;
            let (x, y) = (k % img.width, k / img.width);
            if y > img.height * 2 / 3 && x > img.width / 3 && x < 2 * img.width / 3 {
                ahead_total += 1;
                ahead_road += (c == 2) as usize;
            }
        }
        let f = |i: usize| counts[i] as f64 / n as f64;
        Ok(FrameAnalysis {
            analyzer: format!("модель: {}", self.backend.name()),
            vegetation_fraction: f(0),
            sky_fraction: f(1),
            road_fraction: f(2),
            bare_soil_fraction: f(3),
            edge_density: 0.0,
            road_ahead: ahead_total > 0 && ahead_road * 2 > ahead_total,
            notes: Vec::new(),
        })
    }
}

/// Синтетичний кадр: небо, ліс з боків, сіра дорога, смуга оголеної землі.
pub fn synthetic_frame(width: usize, height: usize) -> RgbImage {
    let mut img = RgbImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let fy = y as f64 / height as f64;
            let fx = x as f64 / width as f64;
            let c = if fy < 0.4 {
                (110, 160, 225)
            } else {
                let half = 0.05 + (fy - 0.4) * 0.6;
                if (fx - 0.5).abs() < half {
                    (128, 128, 125)
                } else if !(0.3..=0.8).contains(&fx) {
                    (40, 120, 35)
                } else if (0.55..0.65).contains(&fy) {
                    (150, 105, 60)
                } else {
                    (95, 140, 60)
                }
            };
            img.set(x, y, c);
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_on_synthetic() {
        let img = synthetic_frame(160, 120);
        let a = ClassicFrameAnalyzer.analyze(&img).unwrap();
        assert!(a.sky_fraction > 0.3, "{a:?}");
        assert!(a.vegetation_fraction > 0.2, "{a:?}");
        assert!(a.road_ahead, "{a:?}");
        let back = RgbImage::parse_ppm(&img.to_ppm()).unwrap();
        assert_eq!(back.data, img.data);
        assert!(RgbImage::parse_ppm(b"P5\n1 1\n255\n\0").is_err());
    }

    struct AllRoad;
    impl InferenceBackend for AllRoad {
        fn name(&self) -> &str {
            "тестова"
        }
        fn infer(&self, _i: &[f32], shape: &[usize]) -> Result<Vec<f32>> {
            let n = shape[1] * shape[2];
            Ok((0..n).flat_map(|_| [0.0, 0.0, 1.0, 0.0, 0.0]).collect())
        }
    }

    #[test]
    fn model_analyzer() {
        let a = ModelFrameAnalyzer { backend: AllRoad }
            .analyze(&synthetic_frame(20, 10))
            .unwrap();
        assert!(a.road_ahead && (a.road_fraction - 1.0).abs() < 1e-9);
    }
}
