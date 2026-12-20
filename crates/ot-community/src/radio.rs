//! Профіль рації: частота, позивний, канал, модуляція.
//!
//! Профіль **не містить місця**: лише необов'язковий грубий регіон, який користувач пише сам («Київщина»).
//! За замовчуванням профіль приватний; групі чи всім — лише за вибором користувача (усім — з явною згодою).
//! Пам'ятайте: у зоні бойових дій передача в ефір може бути обмежена, а постійна частота й позивний полегшують
//! пеленгацію. Таблиця каналів — довідкова, чинні правила користування частотами перевіряйте самі.

use crate::identity::{AuthorId, Identity};
use crate::report::{Body, Signed, Visibility, MAX_CLOCK_SKEW_S, MAX_NOTE_CHARS, PROTOCOL_VERSION};
use ot_core::{Error, Result};
use serde::{Deserialize, Serialize};

/// Канали CB 1–40 (європейська сітка «C», кГц). Канал 15 AM — поширений серед далекобійників в Україні,
/// у Польщі вживана сітка «0», зсунута на −5 кГц (канал 19 = 27,180 МГц).
pub const CB_CHANNELS_KHZ: [u32; 40] = [
    26965, 26975, 26985, 27005, 27015, 27025, 27035, 27055, 27065, 27075, 27085, 27105, 27115,
    27125, 27135, 27155, 27165, 27175, 27185, 27205, 27215, 27225, 27255, 27235, 27245, 27265,
    27275, 27285, 27295, 27305, 27315, 27325, 27335, 27345, 27355, 27365, 27375, 27385, 27395,
    27405,
];

const PMR446_BASE_HZ: u64 = 446_006_250;
const PMR446_STEP_HZ: u64 = 12_500;

pub fn cb_channel_freq_hz(ch: u8) -> Option<u64> {
    (1..=40)
        .contains(&ch)
        .then(|| CB_CHANNELS_KHZ[ch as usize - 1] as u64 * 1000)
}

pub fn cb_channel_of(freq_hz: u64) -> Option<u8> {
    CB_CHANNELS_KHZ
        .iter()
        .position(|k| *k as u64 * 1000 == freq_hz)
        .map(|i| i as u8 + 1)
}

pub fn pmr446_channel_freq_hz(ch: u8) -> Option<u64> {
    (1..=16)
        .contains(&ch)
        .then(|| PMR446_BASE_HZ + (ch as u64 - 1) * PMR446_STEP_HZ)
}

pub fn pmr446_channel_of(freq_hz: u64) -> Option<u8> {
    (1..=16).find(|ch| pmr446_channel_freq_hz(*ch) == Some(freq_hz))
}

/// Людська назва каналу, якщо частота — стандартний канал.
pub fn channel_label(freq_hz: u64) -> Option<String> {
    cb_channel_of(freq_hz)
        .map(|c| format!("CB {c}"))
        .or_else(|| pmr446_channel_of(freq_hz).map(|c| format!("PMR446 {c}")))
}

/// Частота з рядка в МГц: «27.135» або «27,135».
pub fn parse_mhz(s: &str) -> Result<u64> {
    let v: f64 = s
        .trim()
        .replace(',', ".")
        .parse()
        .map_err(|_| Error::invalid(format!("частота '{s}' — очікую МГц, наприклад 27.135")))?;
    if !(1.0..=3000.0).contains(&v) {
        return Err(Error::invalid("частота поза межами 1–3000 МГц"));
    }
    Ok((v * 1e6).round() as u64)
}

pub fn format_mhz(freq_hz: u64) -> String {
    format!("{:.4} МГц", freq_hz as f64 / 1e6)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadioMode {
    Am,
    Fm,
    Usb,
    Lsb,
    Dmr,
    Digital,
}

impl RadioMode {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s.trim().to_lowercase().as_str() {
            "am" | "ам" => RadioMode::Am,
            "fm" | "чм" => RadioMode::Fm,
            "usb" => RadioMode::Usb,
            "lsb" => RadioMode::Lsb,
            "dmr" => RadioMode::Dmr,
            "digital" | "цифра" => RadioMode::Digital,
            _ => {
                return Err(Error::invalid(format!(
                    "модуляція '{s}' — очікую AM, FM, USB, LSB, DMR, digital"
                )))
            }
        })
    }

    pub fn label(&self) -> &'static str {
        match self {
            RadioMode::Am => "AM",
            RadioMode::Fm => "FM",
            RadioMode::Usb => "USB",
            RadioMode::Lsb => "LSB",
            RadioMode::Dmr => "DMR",
            RadioMode::Digital => "цифровий",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RadioBody {
    pub v: u8,
    pub callsign: String,
    pub freq_hz: u64,
    pub mode: RadioMode,
    /// Тон CTCSS у десятих герца (885 = 88,5 Гц).
    pub ctcss_dhz: Option<u16>,
    /// Назва каналу групи, якщо є («канал колони»).
    pub channel: Option<String>,
    /// Грубий регіон, який пише сам користувач («Київщина»). Точного місця в профілі немає.
    pub region: Option<String>,
    pub note: Option<String>,
    pub visibility: Visibility,
    pub updated_at: i64,
    pub expires_at: i64,
    pub author: AuthorId,
}

pub const MAX_RADIO_TTL_S: i64 = 30 * 86_400;

fn short_text(s: &Option<String>, max: usize, what: &str) -> Result<()> {
    if let Some(t) = s {
        if t.chars().count() > max || t.chars().any(|c| c.is_control()) {
            return Err(Error::invalid(format!(
                "{what}: до {max} символів без керівних знаків"
            )));
        }
    }
    Ok(())
}

impl Body for RadioBody {
    const DOMAIN: &'static str = "ot-community/1/radio";

    fn author(&self) -> &str {
        &self.author
    }
    fn visibility(&self) -> Visibility {
        self.visibility
    }
    fn expires_at(&self) -> i64 {
        self.expires_at
    }

    fn validate(&self, now: i64) -> Result<()> {
        if self.v != PROTOCOL_VERSION {
            return Err(Error::invalid("невідома версія профілю рації"));
        }
        let n = self.callsign.chars().count();
        if !(2..=16).contains(&n)
            || !self
                .callsign
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '/'))
        {
            return Err(Error::invalid(
                "позивний: 2–16 літер, цифр, пробілів, '-', '_' або '/'",
            ));
        }
        if !(1_000_000..=3_000_000_000).contains(&self.freq_hz) {
            return Err(Error::invalid("частота поза межами 1–3000 МГц"));
        }
        if let Some(t) = self.ctcss_dhz {
            if !(670..=2541).contains(&t) {
                return Err(Error::invalid("тон CTCSS поза межами 67,0–254,1 Гц"));
            }
        }
        short_text(&self.channel, 24, "канал")?;
        short_text(&self.region, 40, "регіон")?;
        short_text(&self.note, MAX_NOTE_CHARS, "примітка")?;
        if self.updated_at > now + MAX_CLOCK_SKEW_S {
            return Err(Error::invalid("час оновлення профілю в майбутньому"));
        }
        if self.expires_at <= self.updated_at || self.expires_at - self.updated_at > MAX_RADIO_TTL_S
        {
            return Err(Error::invalid(
                "профіль рації діє до 30 діб, потім його треба оновити",
            ));
        }
        Ok(())
    }
}

pub type RadioProfile = Signed<RadioBody>;

impl RadioBody {
    /// Короткий опис для списку.
    pub fn summary_uk(&self) -> String {
        let mut s = format!(
            "{} — {} {}",
            self.callsign,
            format_mhz(self.freq_hz),
            self.mode.label()
        );
        if let Some(c) = channel_label(self.freq_hz) {
            s.push_str(&format!(" ({c})"));
        }
        if let Some(t) = self.ctcss_dhz {
            s.push_str(&format!(", CTCSS {:.1} Гц", t as f64 / 10.0));
        }
        if let Some(c) = &self.channel {
            s.push_str(&format!(", канал «{c}»"));
        }
        if let Some(r) = &self.region {
            s.push_str(&format!(", {r}"));
        }
        s
    }

    /// Попередження щодо частоти (поза звичними безліцензійними діапазонами — нагадування про дозвіл).
    pub fn band_notice_uk(&self) -> Option<&'static str> {
        let f = self.freq_hz;
        let licence_free = (26_965_000..=27_405_000).contains(&f)
            || (446_000_000..=446_200_000).contains(&f)
            || (433_075_000..=434_775_000).contains(&f);
        (!licence_free).then_some(
            "частота поза CB, PMR446 і LPD433 — перевірте, чи маєте дозвіл на користування нею",
        )
    }
}

/// Підписаний профіль рації.
#[allow(clippy::too_many_arguments)]
pub fn compose_profile(
    who: &Identity,
    callsign: &str,
    freq_hz: u64,
    mode: RadioMode,
    ctcss_dhz: Option<u16>,
    channel: Option<String>,
    region: Option<String>,
    note: Option<String>,
    visibility: Visibility,
    now: i64,
    ttl_s: i64,
) -> Result<RadioProfile> {
    let body = RadioBody {
        v: PROTOCOL_VERSION,
        callsign: callsign.trim().to_string(),
        freq_hz,
        mode,
        ctcss_dhz,
        channel,
        region,
        note,
        visibility,
        updated_at: now,
        expires_at: now + ttl_s.clamp(3600, MAX_RADIO_TTL_S),
        author: who.author(),
    };
    let p = RadioProfile::sign(body, who)?;
    p.check(now)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cb_and_pmr_tables() {
        assert_eq!(cb_channel_freq_hz(15), Some(27_135_000));
        assert_eq!(cb_channel_freq_hz(19), Some(27_185_000));
        assert_eq!(cb_channel_freq_hz(23), Some(27_255_000));
        assert_eq!(cb_channel_freq_hz(24), Some(27_235_000));
        assert_eq!(cb_channel_freq_hz(0), None);
        assert_eq!(cb_channel_of(27_405_000), Some(40));
        assert_eq!(pmr446_channel_freq_hz(1), Some(446_006_250));
        assert_eq!(pmr446_channel_freq_hz(16), Some(446_193_750));
        assert_eq!(channel_label(27_135_000).as_deref(), Some("CB 15"));
        assert_eq!(channel_label(446_018_750).as_deref(), Some("PMR446 2"));
        assert_eq!(parse_mhz("27,135").unwrap(), 27_135_000);
        assert!(parse_mhz("0.5").is_err());
    }

    #[test]
    fn profile_signed_and_validated() {
        let me = Identity::from_secret_bytes([5; 32]);
        let p = compose_profile(
            &me,
            "Бульдозер-1",
            27_135_000,
            RadioMode::Am,
            None,
            Some("колона".into()),
            Some("Київщина".into()),
            None,
            Visibility::Group,
            1_000_000,
            7 * 86_400,
        )
        .unwrap();
        p.check(1_000_000).unwrap();
        assert!(p.body.summary_uk().contains("CB 15"));
        assert!(p.body.band_notice_uk().is_none());
        assert!(compose_profile(
            &me,
            "x",
            27_135_000,
            RadioMode::Am,
            None,
            None,
            None,
            None,
            Visibility::Group,
            1_000_000,
            86_400
        )
        .is_err());
        let vhf = compose_profile(
            &me,
            "UT1ABC",
            145_500_000,
            RadioMode::Fm,
            Some(885),
            None,
            None,
            None,
            Visibility::Private,
            0,
            86_400,
        )
        .unwrap();
        assert!(vhf.body.band_notice_uk().is_some());
    }
}
