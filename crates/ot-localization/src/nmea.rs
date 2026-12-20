//! Розбір рядків NMEA 0183 від GNSS-приймача (GGA), окремо для кожної супутникової системи.
//!
//! Позначка відправника в рядку каже, яка система дала рішення: `GP` — GPS, `GL` — ГЛОНАСС,
//! `GA` — Galileo, `GB`/`BD` — BeiDou, `GQ` — QZSS, `GI` — NavIC, `GN` — спільне рішення.
//! Багатосистемні приймачі (наприклад, u-blox) можна налаштувати видавати окремі рішення —
//! тоді [`crate::gnss::GnssGuard::check_multi`] звіряє системи між собою.

use crate::gnss::{Constellation, ConstellationFix, GnssFix};
use ot_core::LocalFrame;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NmeaFix {
    pub system: Constellation,
    /// Час UTC від початку доби, с.
    pub utc_s: f64,
    pub lat: f64,
    pub lon: f64,
    /// 0 — немає рішення, 1 — звичайне, 2 — диференційне, 4/5 — RTK.
    pub quality: u8,
    pub satellites: u8,
    pub hdop: f64,
}

impl NmeaFix {
    /// У локальній системі фільтра; `t` — час фільтра.
    pub fn to_fix(&self, frame: &LocalFrame, t: f64) -> ConstellationFix {
        let (x, y) = frame.to_xy(&ot_core::LatLon::new(self.lat, self.lon));
        ConstellationFix {
            system: self.system,
            fix: GnssFix {
                t,
                x,
                y,
                hdop: self.hdop,
                satellites: self.satellites,
            },
        }
    }
}

fn system(talker: &str) -> Option<Constellation> {
    Some(match talker {
        "GP" => Constellation::Gps,
        "GL" => Constellation::Glonass,
        "GA" => Constellation::Galileo,
        "GB" | "BD" => Constellation::Beidou,
        "GQ" => Constellation::Qzss,
        "GI" => Constellation::Navic,
        "GN" => Constellation::Combined,
        _ => return None,
    })
}

fn degrees(v: &str, hemi: &str, deg_digits: usize) -> Option<f64> {
    if v.len() < deg_digits + 2 {
        return None;
    }
    let d: f64 = v[..deg_digits].parse().ok()?;
    let m: f64 = v[deg_digits..].parse().ok()?;
    let x = d + m / 60.0;
    match hemi {
        "N" | "E" => Some(x),
        "S" | "W" => Some(-x),
        _ => None,
    }
}

/// Один рядок GGA з перевіркою контрольної суми. Інші рядки й рядки без рішення — `None`.
pub fn parse_gga(line: &str) -> Option<NmeaFix> {
    let line = line.trim();
    let body = line.strip_prefix('$')?;
    let (data, sum) = body.rsplit_once('*')?;
    let want = u8::from_str_radix(sum.get(..2)?, 16).ok()?;
    let got = data.bytes().fold(0u8, |a, b| a ^ b);
    if want != got {
        return None;
    }
    let f: Vec<&str> = data.split(',').collect();
    if f.len() < 9 || f[0].len() != 5 || &f[0][2..] != "GGA" {
        return None;
    }
    let sys = system(&f[0][..2])?;
    let quality: u8 = f[6].parse().ok()?;
    if quality == 0 {
        return None;
    }
    let t = f[1];
    let utc_s = if t.len() >= 6 {
        t[..2].parse::<f64>().ok()? * 3600.0
            + t[2..4].parse::<f64>().ok()? * 60.0
            + t[4..].parse::<f64>().ok()?
    } else {
        return None;
    };
    Some(NmeaFix {
        system: sys,
        utc_s,
        lat: degrees(f[2], f[3], 2)?,
        lon: degrees(f[4], f[5], 3)?,
        quality,
        satellites: f[7].parse().unwrap_or(0),
        hdop: f[8].parse().unwrap_or(99.0),
    })
}

/// Усі рішення з журналу NMEA, згруповані за часом (одна епоха — рішення різних систем).
pub fn epochs(text: &str) -> Vec<(f64, Vec<NmeaFix>)> {
    let mut out: Vec<(f64, Vec<NmeaFix>)> = Vec::new();
    for f in text.lines().filter_map(parse_gga) {
        match out.last_mut() {
            Some((t, v)) if (*t - f.utc_s).abs() < 0.05 => v.push(f),
            _ => out.push((f.utc_s, vec![f])),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_sum(body: &str) -> String {
        let s = body.bytes().fold(0u8, |a, b| a ^ b);
        format!("${body}*{s:02X}")
    }

    #[test]
    fn parses_talkers_and_checks_sum() {
        // Київ, 50°27.006' пн. ш., 30°31.404' сх. д.
        let gp = with_sum("GPGGA,123519.00,5027.006,N,03031.404,E,1,09,0.9,180.0,M,26.0,M,,");
        let f = parse_gga(&gp).unwrap();
        assert_eq!(f.system, Constellation::Gps);
        assert!((f.lat - 50.4501).abs() < 1e-4 && (f.lon - 30.5234).abs() < 1e-4);
        assert_eq!((f.satellites, f.quality), (9, 1));
        assert!((f.utc_s - 45319.0).abs() < 1e-6);
        let gl = with_sum("GLGGA,123519.00,5027.010,N,03031.400,E,1,07,1.1,180.0,M,26.0,M,,");
        assert_eq!(parse_gga(&gl).unwrap().system, Constellation::Glonass);
        // зіпсована контрольна сума і «немає рішення»
        assert!(parse_gga(&gp.replace("5027", "5028")).is_none());
        let none = with_sum("GAGGA,123519.00,,,,,0,00,99.9,,M,,M,,");
        assert!(parse_gga(&none).is_none());
        let ep = epochs(&format!("{gp}\n{gl}\n$GPRMC,ignored*00\n"));
        assert_eq!(ep.len(), 1);
        assert_eq!(ep[0].1.len(), 2);
    }
}
