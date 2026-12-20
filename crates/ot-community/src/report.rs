//! Позначки, голоси й підписаний конверт.
//!
//! Підписується канонічний JSON тіла (порядок полів фіксований, координати й вимірювання — цілі числа),
//! тому підпис перевіряється на будь-якому пристрої після будь-якого способу передачі.

use crate::identity::{self, AuthorId, Identity};
use crate::kinds::{Measure, ReportKind};
use ot_core::{Error, LatLon, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u8 = 1;
pub const MAX_NOTE_CHARS: usize = 140;
/// Наскільки час у позначці може випереджати наш годинник.
pub const MAX_CLOCK_SKEW_S: i64 = 600;

/// Кому видно. Порядок важливий: Private < Group < Public.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Лише на цьому пристрої.
    #[default]
    Private,
    /// Своя група: обмін файлом зі знайомими або сервер групи з паролем.
    Group,
    /// Усім користувачам застосунку (лише з явною згодою в налаштуваннях).
    Public,
}

impl Visibility {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_lowercase().as_str() {
            "private" | "приватно" | "лише_я" | "я" => Ok(Visibility::Private),
            "group" | "група" | "свої" => Ok(Visibility::Group),
            "public" | "усім" | "всім" | "публічно" => Ok(Visibility::Public),
            _ => Err(Error::invalid(format!(
                "видимість '{s}' — очікую private, group або public"
            ))),
        }
    }

    pub fn label_uk(&self) -> &'static str {
        match self {
            Visibility::Private => "лише я",
            Visibility::Group => "своя група",
            Visibility::Public => "усі користувачі",
        }
    }
}

/// Те, що підписує автор.
pub trait Body: Serialize + DeserializeOwned + Clone {
    /// Розділювач доменів підпису, щоб підпис голосу не можна було видати за підпис позначки.
    const DOMAIN: &'static str;
    fn author(&self) -> &str;
    fn visibility(&self) -> Visibility;
    fn expires_at(&self) -> i64;
    fn validate(&self, now: i64) -> Result<()>;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(bound = "B: Body")]
pub struct Signed<B: Body> {
    pub id: String,
    pub body: B,
    pub sig: String,
}

fn canonical<B: Body>(body: &B) -> Result<Vec<u8>> {
    let mut v = B::DOMAIN.as_bytes().to_vec();
    v.push(b'\n');
    v.extend(serde_json::to_vec(body)?);
    Ok(v)
}

impl<B: Body> Signed<B> {
    pub fn sign(body: B, who: &Identity) -> Result<Self> {
        if body.author() != who.author() {
            return Err(Error::invalid(
                "автор у тілі не збігається з ключем підпису",
            ));
        }
        let bytes = canonical(&body)?;
        Ok(Self {
            id: identity::content_id(&bytes),
            sig: who.sign(&bytes),
            body,
        })
    }

    /// Підпис і ідентифікатор справжні.
    pub fn verify(&self) -> Result<()> {
        let bytes = canonical(&self.body)?;
        if identity::content_id(&bytes) != self.id {
            return Err(Error::invalid("ідентифікатор не відповідає вмісту"));
        }
        if !identity::verify(self.body.author(), &bytes, &self.sig) {
            return Err(Error::invalid("підпис недійсний"));
        }
        Ok(())
    }

    /// Підпис справжній і вміст правдоподібний на момент `now`.
    pub fn check(&self, now: i64) -> Result<()> {
        self.verify()?;
        self.body.validate(now)
    }

    pub fn is_active(&self, now: i64) -> bool {
        self.body.expires_at() > now
    }
}

fn check_note(note: &Option<String>) -> Result<()> {
    if let Some(n) = note {
        if n.chars().count() > MAX_NOTE_CHARS {
            return Err(Error::invalid(format!(
                "примітка довша за {MAX_NOTE_CHARS} символів"
            )));
        }
        if n.chars().any(|c| c.is_control()) {
            return Err(Error::invalid("примітка містить керівні символи"));
        }
    }
    Ok(())
}

fn check_times(created: i64, expires: i64, max_ttl: i64, now: i64) -> Result<()> {
    if created > now + MAX_CLOCK_SKEW_S {
        return Err(Error::invalid("час створення в майбутньому"));
    }
    if expires <= created {
        return Err(Error::invalid(
            "термін дії закінчується раніше, ніж створено",
        ));
    }
    if expires - created > max_ttl {
        return Err(Error::invalid(
            "термін дії довший за дозволений для цього виду",
        ));
    }
    Ok(())
}

fn check_author(a: &str) -> Result<()> {
    if a.len() != 64 || !a.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::invalid(
            "автор має бути відкритим ключем (64 hex-символи)",
        ));
    }
    Ok(())
}

/// Координати в мільйонних частках градуса (≈ 0,1 м) — без дробів у підписаному тексті.
pub fn to_e6(p: LatLon) -> (i32, i32) {
    ((p.lat * 1e6).round() as i32, (p.lon * 1e6).round() as i32)
}

pub fn from_e6(lat: i32, lon: i32) -> LatLon {
    LatLon::new(lat as f64 / 1e6, lon as f64 / 1e6)
}

/// Тіло позначки.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReportBody {
    pub v: u8,
    pub kind: ReportKind,
    pub lat_e6: i32,
    pub lon_e6: i32,
    /// Радіус невизначеності місця, м (з урахуванням загрублення).
    pub precision_m: u32,
    /// Секунди Unix (округлені для поширюваних позначок).
    pub created_at: i64,
    pub expires_at: i64,
    /// Вимірювання на місці: висота, ширина проїзду, маса (кожне не більше одного разу).
    pub measures: Vec<Measure>,
    pub note: Option<String>,
    pub visibility: Visibility,
    pub author: AuthorId,
}

impl ReportBody {
    pub fn measure(&self, unit: &str) -> Option<&Measure> {
        self.measures.iter().find(|m| m.unit() == unit)
    }

    pub fn location(&self) -> LatLon {
        from_e6(self.lat_e6, self.lon_e6)
    }
}

impl Body for ReportBody {
    const DOMAIN: &'static str = "ot-community/1/report";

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
            return Err(Error::invalid(format!(
                "невідома версія позначки {}",
                self.v
            )));
        }
        check_author(&self.author)?;
        if !(-90_000_000..=90_000_000).contains(&self.lat_e6)
            || !(-180_000_000..=180_000_000).contains(&self.lon_e6)
        {
            return Err(Error::invalid("координати поза межами"));
        }
        if self.precision_m > 50_000 {
            return Err(Error::invalid("надто груба точність місця"));
        }
        check_times(self.created_at, self.expires_at, self.kind.max_ttl_s(), now)?;
        if self.visibility > self.kind.max_visibility() {
            return Err(Error::invalid(format!(
                "«{}» не можна показувати ширше, ніж {}",
                self.kind.label_uk(),
                self.kind.max_visibility().label_uk()
            )));
        }
        self.kind.validate_measures(&self.measures)?;
        check_note(&self.note)
    }
}

pub type Report = Signed<ReportBody>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Бачу, позначка правдива.
    Confirm,
    /// Перешкоди вже немає або не було.
    Refute,
}

/// Голос водія щодо чужої позначки. Теж видає, що водій був поруч, тому має видимість і затримку.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoteBody {
    pub v: u8,
    pub report_id: String,
    pub verdict: Verdict,
    pub at: i64,
    /// Голос живе не довше за позначку.
    pub expires_at: i64,
    pub visibility: Visibility,
    pub author: AuthorId,
}

impl Body for VoteBody {
    const DOMAIN: &'static str = "ot-community/1/vote";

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
            return Err(Error::invalid(format!("невідома версія голосу {}", self.v)));
        }
        check_author(&self.author)?;
        if self.report_id.len() != 32 || !self.report_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::invalid(
                "неправильний ідентифікатор позначки в голосі",
            ));
        }
        check_times(self.at, self.expires_at, 365 * 86_400, now)
    }
}

pub type Vote = Signed<VoteBody>;

pub const MAX_COMMENT_CHARS: usize = 280;

/// Чи схожий текст на точні координати (два дробові числа з трьома й більше знаками після коми).
/// Такий коментар звів би нанівець загрублення місця, тому не приймається.
pub fn looks_like_coordinates(text: &str) -> bool {
    let mut found = 0;
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let int_len = i - start;
            if i + 1 < chars.len()
                && (chars[i] == '.' || chars[i] == ',')
                && chars[i + 1].is_ascii_digit()
            {
                i += 1;
                let fs = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                if (1..=3).contains(&int_len) && i - fs >= 3 {
                    found += 1;
                }
            }
        } else {
            i += 1;
        }
    }
    found >= 2
}

/// Коментар в обговоренні позначки («вирва вже засипана», «об'їзд через село праворуч»).
/// Видимість не ширша за саму позначку, поширюється з тією самою затримкою.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentBody {
    pub v: u8,
    pub report_id: String,
    pub text: String,
    pub at: i64,
    pub expires_at: i64,
    pub visibility: Visibility,
    pub author: AuthorId,
}

impl Body for CommentBody {
    const DOMAIN: &'static str = "ot-community/1/comment";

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
            return Err(Error::invalid(format!(
                "невідома версія коментаря {}",
                self.v
            )));
        }
        check_author(&self.author)?;
        if self.report_id.len() != 32 || !self.report_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::invalid(
                "неправильний ідентифікатор позначки в коментарі",
            ));
        }
        let t = self.text.trim();
        if t.is_empty() || t.chars().count() > MAX_COMMENT_CHARS {
            return Err(Error::invalid(format!(
                "коментар: від 1 до {MAX_COMMENT_CHARS} символів"
            )));
        }
        if t.chars().any(|c| c.is_control() && c != '\n') {
            return Err(Error::invalid("коментар містить керівні символи"));
        }
        if looks_like_coordinates(t) {
            return Err(Error::invalid(
                "у коментарі не пишіть точних координат: вони видають місце точніше, ніж загрублена позначка",
            ));
        }
        check_times(self.at, self.expires_at, 365 * 86_400, now)
    }
}

pub type Comment = Signed<CommentBody>;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn body(who: &Identity, kind: ReportKind, at: LatLon, now: i64) -> ReportBody {
        let (lat_e6, lon_e6) = to_e6(at);
        ReportBody {
            v: PROTOCOL_VERSION,
            kind,
            lat_e6,
            lon_e6,
            precision_m: 10,
            created_at: now,
            expires_at: now + kind.default_ttl_s(),
            measures: vec![],
            note: None,
            visibility: Visibility::Public,
            author: who.author(),
        }
    }

    #[test]
    fn signed_report_roundtrips_through_json() {
        let me = Identity::from_secret_bytes([3; 32]);
        let mut b = body(
            &me,
            ReportKind::LowClearance,
            LatLon::new(50.4501, 30.5234),
            1_000_000,
        );
        b.measures = vec![Measure::HeightCm(415)];
        b.note = Some("Шляхопровід над залізницею, знак 4,5 м — насправді нижче".into());
        let r = Report::sign(b, &me).unwrap();
        let json = serde_json::to_string(&r).unwrap();
        let back: Report = serde_json::from_str(&json).unwrap();
        back.check(1_000_100).unwrap();
        assert_eq!(back.id, r.id);
    }

    #[test]
    fn tampering_is_detected() {
        let me = Identity::from_secret_bytes([3; 32]);
        let r = Report::sign(
            body(&me, ReportKind::Accident, LatLon::new(50.0, 30.0), 1_000),
            &me,
        )
        .unwrap();
        let mut moved = r.clone();
        moved.body.lat_e6 += 1000;
        assert!(moved.verify().is_err());
        let mut forged = r.clone();
        let other = Identity::from_secret_bytes([4; 32]);
        forged.body.author = other.author();
        assert!(forged.verify().is_err());
    }

    #[test]
    fn cannot_sign_for_someone_else() {
        let me = Identity::from_secret_bytes([3; 32]);
        let other = Identity::from_secret_bytes([4; 32]);
        let b = body(&other, ReportKind::Accident, LatLon::new(50.0, 30.0), 1_000);
        assert!(Report::sign(b, &me).is_err());
    }

    #[test]
    fn validation_rejects_implausible() {
        let me = Identity::from_secret_bytes([3; 32]);
        let now = 10_000_000;
        let mut b = body(&me, ReportKind::Accident, LatLon::new(50.0, 30.0), now);
        b.expires_at = now + 30 * 86_400;
        assert!(Report::sign(b, &me).unwrap().check(now).is_err());
        let mut b = body(
            &me,
            ReportKind::Accident,
            LatLon::new(50.0, 30.0),
            now + 3600,
        );
        b.expires_at = now + 7200;
        assert!(
            Report::sign(b, &me).unwrap().check(now).is_err(),
            "майбутнє"
        );
        let mut b = body(&me, ReportKind::Accident, LatLon::new(50.0, 30.0), now);
        b.note = Some("x".repeat(MAX_NOTE_CHARS + 1));
        assert!(Report::sign(b, &me).unwrap().check(now).is_err());
    }

    #[test]
    fn vote_signature_cannot_pass_as_report() {
        let me = Identity::from_secret_bytes([3; 32]);
        let v = Vote::sign(
            VoteBody {
                v: PROTOCOL_VERSION,
                report_id: "0".repeat(32),
                verdict: Verdict::Confirm,
                at: 100,
                expires_at: 200,
                visibility: Visibility::Group,
                author: me.author(),
            },
            &me,
        )
        .unwrap();
        v.check(150).unwrap();
        assert!(Visibility::Private < Visibility::Group && Visibility::Group < Visibility::Public);
    }

    #[test]
    fn coordinates_in_text_detected() {
        assert!(looks_like_coordinates("стою тут 50.4501, 30.5234"));
        assert!(looks_like_coordinates("50,450123 30,523456"));
        assert!(!looks_like_coordinates(
            "вирва 2,5 м завширшки, об'їзд 300 м"
        ));
        assert!(!looks_like_coordinates("висота 4.10 і ширина 7.00"));
        assert!(!looks_like_coordinates("траса М-06, 125 км"));
    }
}
