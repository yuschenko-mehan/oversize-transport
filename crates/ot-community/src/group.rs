//! Наскрізне шифрування для своєї групи.
//!
//! Записи з видимістю «своя група» перед тим, як покинути пристрій (пакет-файл чи сервер групи),
//! запечатуються спільним ключем групи (XChaCha20-Poly1305). Сервер групи бачить лише:
//! короткий ідентифікатор ключа, день, після якого запис можна видалити, і шифротекст
//! вирівняної довжини. Хто тримає сервер чи знайшов флешку, не дізнається ні місця, ні виду позначки,
//! ні автора. Підпис автора (Ed25519) лежить усередині й перевіряється після розшифрування, як і раніше.
//!
//! * **Ключ групи** — 32 випадкові байти. Передається лише особисто: код `otg1-…` (QR, папірець,
//!   месенджер із перевіркою співрозмовника). Ніколи не йде на сервер.
//! * **Новий учасник** отримує код і бачить усі записи групи, які ще не прострочені.
//! * **Хтось вийшов з групи** — `rotate`: новий ключ іде лише тим, хто лишився; старий ключ
//!   далі розшифровує вже отримане, але нове запечатується лише новим.
//! * Публічні записи («усім») не шифруються: вони й так для всіх і мають бути перевірними на ретрансляторі.
//!
//! Чого шифрування не ховає: що пристрій із цим паролем говорить із сервером, скільки записів і коли.

use crate::identity::{self, from_hex, to_hex};
use crate::radio::RadioProfile;
use crate::report::{Comment, Report, Visibility, Vote};
use crate::sync::Bundle;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ot_core::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const SEAL_DOMAIN: &str = "ot-community/1/sealed";
pub const SEAL_VERSION: u8 = 1;
pub const CODE_PREFIX: &str = "otg1-";
/// Розмір блоку вирівнювання відкритого тексту: записи різних видів мають однакову довжину шифротексту.
pub const PAD_BLOCK: usize = 1024;
/// Найбільший запечатаний запис (шифротекст до кодування), байт.
pub const MAX_SEALED_BYTES: usize = 32 * 1024;
/// Найдовший термін зберігання запечатаного запису: рік для позначок про споруди плюс запас на округлення.
pub const MAX_SEALED_TTL_S: i64 = 367 * 86_400;
pub const KEYRING_FILE: &str = "group.keys";

/// Ідентифікатор ключа групи: 16 hex-символів, видно серверу, нічого не каже про вміст.
pub fn key_id(key: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(b"ot-community/group-id\n");
    h.update(key);
    to_hex(&h.finalize()[..8])
}

/// Код для передачі ключа людині: `otg1-` + base64url(ключ ‖ 2 байти контрольної суми).
pub fn encode_code(key: &[u8; 32]) -> String {
    let mut v = key.to_vec();
    v.extend_from_slice(&Sha256::digest(key)[..2]);
    format!("{CODE_PREFIX}{}", URL_SAFE_NO_PAD.encode(v))
}

/// Розбирає код ключа групи (пробіли й переноси рядків ігноруються).
pub fn decode_code(code: &str) -> Result<[u8; 32]> {
    let s: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let body = s
        .strip_prefix(CODE_PREFIX)
        .ok_or_else(|| Error::invalid("код ключа групи має починатися з otg1-"))?;
    let v = URL_SAFE_NO_PAD
        .decode(body)
        .map_err(|_| Error::invalid("код ключа групи пошкоджено"))?;
    if v.len() != 34 {
        return Err(Error::invalid("код ключа групи неповний"));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&v[..32]);
    if Sha256::digest(key)[..2] != v[32..] {
        return Err(Error::invalid(
            "у коді ключа групи помилка (не збігається контрольна сума)",
        ));
    }
    Ok(key)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupKey {
    pub id: String,
    /// Ключ, hex. Лише на пристрої (файл з правами 0600).
    pub key: String,
    /// Назва для людини, лише локально.
    pub name: String,
    pub added_at: i64,
    /// Коли ключ замінено новим: ним більше не запечатують, лише розшифровують.
    pub retired_at: Option<i64>,
}

impl GroupKey {
    fn bytes(&self) -> Result<[u8; 32]> {
        let v = from_hex(&self.key)?;
        v.try_into()
            .map_err(|_| Error::invalid("ключ групи має бути 32 байти"))
    }

    pub fn code(&self) -> Result<String> {
        Ok(encode_code(&self.bytes()?))
    }
}

/// Ключі груп на цьому пристрої. Запечатує активний ключ (останній не замінений), розшифровують усі.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyRing {
    pub keys: Vec<GroupKey>,
}

impl KeyRing {
    pub fn load(dir: &Path) -> Result<Self> {
        let p = dir.join(KEYRING_FILE);
        if !p.exists() {
            return Ok(Self::default());
        }
        let r: Self = serde_json::from_str(&std::fs::read_to_string(p)?)?;
        for k in &r.keys {
            if key_id(&k.bytes()?) != k.id {
                return Err(Error::invalid(format!(
                    "ключ групи {} пошкоджено у файлі {KEYRING_FILE}",
                    k.id
                )));
            }
        }
        Ok(r)
    }

    /// Зберігає з правами 0600 (Unix).
    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{KEYRING_FILE}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        write_private(&tmp, &serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, dir.join(KEYRING_FILE))?;
        Ok(())
    }

    pub fn active(&self) -> Option<&GroupKey> {
        self.keys.iter().rev().find(|k| k.retired_at.is_none())
    }

    fn find(&self, id: &str) -> Option<&GroupKey> {
        self.keys.iter().find(|k| k.id == id)
    }

    /// Додає ключ і робить його активним (попередній активний вважається заміненим).
    pub fn add(&mut self, key: [u8; 32], name: &str, now: i64) -> &GroupKey {
        let id = key_id(&key);
        for k in self.keys.iter_mut().filter(|k| k.retired_at.is_none()) {
            k.retired_at = Some(now);
        }
        self.keys.retain(|k| k.id != id);
        self.keys.push(GroupKey {
            id,
            key: to_hex(&key),
            name: name.trim().chars().take(60).collect(),
            added_at: now,
            retired_at: None,
        });
        self.keys.last().expect("щойно додано")
    }

    /// Новий випадковий ключ групи.
    pub fn create(&mut self, name: &str, now: i64) -> Result<&GroupKey> {
        let mut k = [0u8; 32];
        identity::fill_random(&mut k)?;
        Ok(self.add(k, name, now))
    }

    /// Новий ключ для тієї ж групи (після виходу учасника). Назва переходить від попереднього.
    pub fn rotate(&mut self, now: i64) -> Result<&GroupKey> {
        let name = self
            .active()
            .map(|k| k.name.clone())
            .ok_or_else(|| Error::invalid("немає ключа групи, який можна замінити"))?;
        self.create(&name, now)
    }

    /// Прибирає ключ за початком ідентифікатора. Записи, запечатані ним, більше не розшифруються.
    pub fn forget(&mut self, prefix: &str) -> Result<GroupKey> {
        let p = prefix.trim().to_lowercase();
        if p.len() < 4 {
            return Err(Error::invalid(
                "вкажіть щонайменше 4 символи ідентифікатора ключа",
            ));
        }
        let hits: Vec<usize> = (0..self.keys.len())
            .filter(|&i| self.keys[i].id.starts_with(&p))
            .collect();
        match hits.as_slice() {
            [i] => Ok(self.keys.remove(*i)),
            [] => Err(Error::invalid(format!("ключа {p}… немає"))),
            _ => Err(Error::invalid(format!(
                "кілька ключів починаються з {p}, уточніть"
            ))),
        }
    }

    /// Ключі, замінені давніше за `older_than_s`, — ними вже нічого чинного не запечатано.
    pub fn drop_retired(&mut self, older_than_s: i64, now: i64) -> usize {
        let n = self.keys.len();
        self.keys
            .retain(|k| k.retired_at.is_none_or(|t| now - t < older_than_s));
        n - self.keys.len()
    }
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::write(path, data)?;
    Ok(())
}

/// Запечатаний запис. Усе, що бачить сервер.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    pub v: u8,
    /// Ідентифікатор ключа групи.
    pub group: String,
    /// Після цього часу запис можна видалити (термін дії, округлений угору до доби UTC).
    pub expires_at: i64,
    /// 24 байти, base64url.
    pub nonce: String,
    /// Шифротекст з тегом автентичності, base64url.
    pub ct: String,
}

impl Sealed {
    /// Ідентифікатор для відкидання повторів (від шифротексту).
    pub fn id(&self) -> String {
        identity::content_id(format!("{}\n{}\n{}", self.group, self.nonce, self.ct).as_bytes())
    }

    /// Перевірка формату без ключа — те, що може зробити сервер.
    pub fn check_shape(&self, now: i64) -> Result<()> {
        if self.v != SEAL_VERSION {
            return Err(Error::invalid("невідома версія запечатаного запису"));
        }
        if self.group.len() != 16 || !self.group.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::invalid("неправильний ідентифікатор групи"));
        }
        if self.expires_at <= now {
            return Err(Error::invalid("термін дії минув"));
        }
        if self.expires_at - now > MAX_SEALED_TTL_S {
            return Err(Error::invalid("задовгий термін зберігання"));
        }
        let n = URL_SAFE_NO_PAD
            .decode(&self.nonce)
            .map_err(|_| Error::invalid("пошкоджений nonce"))?;
        if n.len() != 24 {
            return Err(Error::invalid("nonce має бути 24 байти"));
        }
        if self.ct.len() > MAX_SEALED_BYTES * 4 / 3 + 4 {
            return Err(Error::invalid("запечатаний запис завеликий"));
        }
        Ok(())
    }
}

/// Один запис усередині конверта.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "x", rename_all = "snake_case")]
enum Inner {
    Report(Report),
    Vote(Vote),
    Radio(RadioProfile),
    Comment(Comment),
}

impl Inner {
    fn expires_at(&self) -> i64 {
        match self {
            Inner::Report(r) => r.body.expires_at,
            Inner::Vote(v) => v.body.expires_at,
            Inner::Radio(p) => p.body.expires_at,
            Inner::Comment(c) => c.body.expires_at,
        }
    }

    fn visibility(&self) -> Visibility {
        match self {
            Inner::Report(r) => r.body.visibility,
            Inner::Vote(v) => v.body.visibility,
            Inner::Radio(p) => p.body.visibility,
            Inner::Comment(c) => c.body.visibility,
        }
    }
}

fn aad(group: &str, expires_at: i64) -> Vec<u8> {
    format!("{SEAL_DOMAIN}\n{group}\n{expires_at}").into_bytes()
}

fn round_up_day(t: i64) -> i64 {
    (t + 86_399).div_euclid(86_400) * 86_400
}

fn pad(json: &[u8]) -> Vec<u8> {
    let mut v = (json.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(json);
    let total = v.len().div_ceil(PAD_BLOCK) * PAD_BLOCK;
    v.resize(total, 0);
    v
}

fn unpad(v: &[u8]) -> Result<&[u8]> {
    let n = v
        .get(..4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
        .ok_or_else(|| Error::invalid("порожній запечатаний запис"))?;
    v.get(4..4 + n)
        .ok_or_else(|| Error::invalid("пошкоджене вирівнювання"))
}

fn seal_one(k: &GroupKey, item: &Inner) -> Result<Sealed> {
    let key = k.bytes()?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let mut nonce = [0u8; 24];
    identity::fill_random(&mut nonce)?;
    let expires_at = round_up_day(item.expires_at());
    let msg = pad(&serde_json::to_vec(item)?);
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &msg,
                aad: &aad(&k.id, expires_at),
            },
        )
        .map_err(|_| Error::invalid("не вдалося запечатати запис"))?;
    if ct.len() > MAX_SEALED_BYTES {
        return Err(Error::invalid("запис завеликий для запечатування"));
    }
    Ok(Sealed {
        v: SEAL_VERSION,
        group: k.id.clone(),
        expires_at,
        nonce: URL_SAFE_NO_PAD.encode(nonce),
        ct: URL_SAFE_NO_PAD.encode(ct),
    })
}

fn open_one(k: &GroupKey, s: &Sealed) -> Result<Inner> {
    let key = k.bytes()?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let nonce = URL_SAFE_NO_PAD
        .decode(&s.nonce)
        .map_err(|_| Error::invalid("пошкоджений nonce"))?;
    if nonce.len() != 24 {
        return Err(Error::invalid("nonce має бути 24 байти"));
    }
    let ct = URL_SAFE_NO_PAD
        .decode(&s.ct)
        .map_err(|_| Error::invalid("пошкоджений шифротекст"))?;
    let pt = cipher
        .decrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &ct,
                aad: &aad(&s.group, s.expires_at),
            },
        )
        .map_err(|_| {
            Error::invalid("запис не розшифровується цим ключем (підробка чи пошкодження)")
        })?;
    let item: Inner = serde_json::from_slice(unpad(&pt)?)?;
    if item.visibility() != Visibility::Group {
        return Err(Error::invalid(
            "у конверті групи може лежати лише запис «своя група»",
        ));
    }
    if item.expires_at() > s.expires_at {
        return Err(Error::invalid("термін дії запису довший, ніж на конверті"));
    }
    Ok(item)
}

/// Запечатує всі записи «своя група» в пакеті активним ключем. Записи «усім» лишаються відкритими.
/// Повертає, скільки запечатано. Без ключа — помилка, щоб не відправити відкритим тексом випадково.
pub fn seal_bundle(b: &mut Bundle, ring: &KeyRing) -> Result<usize> {
    let k = ring.active().ok_or_else(|| {
        Error::invalid("немає ключа групи: oversize community group new або join")
    })?;
    let mut items = Vec::new();
    let g = |v: Visibility| v == Visibility::Group;
    let (keep, take): (Vec<_>, Vec<_>) = b.reports.drain(..).partition(|r| !g(r.body.visibility));
    b.reports = keep;
    items.extend(take.into_iter().map(Inner::Report));
    let (keep, take): (Vec<_>, Vec<_>) = b.votes.drain(..).partition(|v| !g(v.body.visibility));
    b.votes = keep;
    items.extend(take.into_iter().map(Inner::Vote));
    let (keep, take): (Vec<_>, Vec<_>) = b.radio.drain(..).partition(|p| !g(p.body.visibility));
    b.radio = keep;
    items.extend(take.into_iter().map(Inner::Radio));
    let (keep, take): (Vec<_>, Vec<_>) = b.comments.drain(..).partition(|c| !g(c.body.visibility));
    b.comments = keep;
    items.extend(take.into_iter().map(Inner::Comment));
    for it in &items {
        b.sealed.push(seal_one(k, it)?);
    }
    Ok(items.len())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenStats {
    pub opened: usize,
    /// Запечатано ключем, якого на пристрої немає (інша група чи ключ, який ще не отримали).
    pub unknown_key: usize,
    /// Не розшифрувалося або всередині щось не те.
    pub failed: Vec<String>,
}

/// Розшифровує запечатані записи відомими ключами й кладе їх у звичайні списки пакета (далі —
/// звичайна перевірка підписів у [`crate::Store::import`]). Нерозшифровані записи прибирає.
pub fn open_bundle(b: &mut Bundle, ring: &KeyRing, now: i64) -> OpenStats {
    let mut st = OpenStats::default();
    for s in std::mem::take(&mut b.sealed) {
        if let Err(e) = s.check_shape(now) {
            st.failed.push(e.to_string());
            continue;
        }
        let Some(k) = ring.find(&s.group) else {
            st.unknown_key += 1;
            continue;
        };
        match open_one(k, &s) {
            Ok(Inner::Report(r)) => b.reports.push(r),
            Ok(Inner::Vote(v)) => b.votes.push(v),
            Ok(Inner::Radio(p)) => b.radio.push(p),
            Ok(Inner::Comment(c)) => b.comments.push(c),
            Err(e) => {
                st.failed.push(e.to_string());
                continue;
            }
        }
        st.opened += 1;
    }
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;
    use crate::kinds::ReportKind;
    use crate::store::Store;

    const NOW: i64 = 1_766_000_000;

    fn ring(seed: u8) -> KeyRing {
        let mut r = KeyRing::default();
        r.add([seed; 32], "колона", NOW);
        r
    }

    fn store_with(vis: Visibility) -> (Identity, Store) {
        let id = Identity::from_secret_bytes([3; 32]);
        let mut st = Store::default();
        st.policy.public_consent = true;
        st.policy.jitter = false;
        st.policy.dynamic_delay_s = 0;
        st.policy.static_delay_s = 0;
        let mut d = crate::store::tests::draft(ReportKind::LowClearance, vis, 50.45);
        d.measures = vec![crate::kinds::Measure::HeightCm(410)];
        st.add_own_report(&d, &id, NOW).unwrap();
        (id, st)
    }

    #[test]
    fn code_roundtrip_and_checksum() {
        let key = [42u8; 32];
        let c = encode_code(&key);
        assert!(c.starts_with(CODE_PREFIX));
        assert_eq!(decode_code(&c).unwrap(), key);
        // пробіли й перенос рядка з папірця не заважають
        let spaced = format!("{} {}\n", &c[..20], &c[20..]);
        assert_eq!(decode_code(&spaced).unwrap(), key);
        // одна помилка в коді — відмова, а не чужий ключ
        let mut bad: Vec<char> = c.chars().collect();
        let i = 10;
        bad[i] = if bad[i] == 'A' { 'B' } else { 'A' };
        assert!(decode_code(&bad.into_iter().collect::<String>()).is_err());
        assert!(decode_code("hello").is_err());
    }

    #[test]
    fn server_sees_no_content() {
        let (id, st) = store_with(Visibility::Group);
        let mut b = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        assert_eq!(b.reports.len(), 1);
        let n = seal_bundle(&mut b, &ring(1)).unwrap();
        assert_eq!(n, 1);
        assert!(b.reports.is_empty());
        let json = serde_json::to_string(&b).unwrap();
        // ні автора, ні виду, ні координат, ні виміру у відкритому вигляді
        assert!(!json.contains(&id.author()));
        assert!(!json.contains("low_clearance"));
        assert!(!json.contains("50450000"));
        assert!(!json.contains("height"));
        assert_eq!(b.sealed[0].expires_at % 86_400, 0);
    }

    #[test]
    fn member_opens_and_imports() {
        let (id, st) = store_with(Visibility::Group);
        let mut b = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        seal_bundle(&mut b, &ring(1)).unwrap();
        let wire = serde_json::to_vec(&b).unwrap();

        let mut got: Bundle = serde_json::from_slice(&wire).unwrap();
        let os = open_bundle(&mut got, &ring(1), NOW + 2);
        assert_eq!(os.opened, 1);
        assert!(got.sealed.is_empty());
        let mut other = Store::default();
        let ms = other.import(&got, Visibility::Group, NOW + 2);
        assert_eq!(ms.added, 1, "{:?}", ms.rejected);
    }

    #[test]
    fn outsider_and_tamper_rejected() {
        let (id, st) = store_with(Visibility::Group);
        let mut b = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        seal_bundle(&mut b, &ring(1)).unwrap();

        // чужа група: ключа немає
        let mut x = b.clone();
        let os = open_bundle(&mut x, &ring(2), NOW + 2);
        assert_eq!((os.opened, os.unknown_key), (0, 1));
        assert!(x.reports.is_empty());

        // підмінений день видалення (сервер хоче тримати довше) — тег не сходиться
        let mut y = b.clone();
        y.sealed[0].expires_at += 86_400;
        let os = open_bundle(&mut y, &ring(1), NOW + 2);
        assert_eq!(os.opened, 0);
        assert_eq!(os.failed.len(), 1);

        // зіпсований шифротекст
        let mut z = b.clone();
        let mut ct = URL_SAFE_NO_PAD.decode(&z.sealed[0].ct).unwrap();
        ct[5] ^= 1;
        z.sealed[0].ct = URL_SAFE_NO_PAD.encode(ct);
        assert_eq!(open_bundle(&mut z, &ring(1), NOW + 2).failed.len(), 1);
    }

    #[test]
    fn public_items_stay_open() {
        let (id, st) = store_with(Visibility::Public);
        let mut b = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        assert_eq!(seal_bundle(&mut b, &ring(1)).unwrap(), 0);
        assert_eq!(b.reports.len(), 1);
        assert!(b.sealed.is_empty());
    }

    #[test]
    fn no_key_no_silent_plaintext() {
        let (id, st) = store_with(Visibility::Group);
        let mut b = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        assert!(seal_bundle(&mut b, &KeyRing::default()).is_err());
    }

    #[test]
    fn rotation_old_key_still_reads() {
        let (id, st) = store_with(Visibility::Group);
        let mut r = ring(1);
        let mut old = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        seal_bundle(&mut old, &r).unwrap();
        let old_id = r.active().unwrap().id.clone();
        r.rotate(NOW + 10).unwrap();
        assert_ne!(r.active().unwrap().id, old_id);
        assert_eq!(r.keys.len(), 2);
        // старі записи досі читаються
        assert_eq!(open_bundle(&mut old.clone(), &r, NOW + 20).opened, 1);
        // нові запечатані новим ключем: учасник лише зі старим не прочитає
        let mut new = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        seal_bundle(&mut new, &r).unwrap();
        assert_eq!(new.sealed[0].group, r.active().unwrap().id);
        assert_eq!(open_bundle(&mut new, &ring(1), NOW + 20).unknown_key, 1);
        // замінений ключ прибирається, коли все, що ним запечатано, прострочилося
        assert_eq!(
            r.drop_retired(MAX_SEALED_TTL_S, NOW + 10 + MAX_SEALED_TTL_S),
            1
        );
        assert_eq!(r.keys.len(), 1);
    }

    #[test]
    fn padding_hides_length() {
        let (id, st) = store_with(Visibility::Group);
        let mut a = st.export(&id.author(), Visibility::Group, false, NOW + 1);
        seal_bundle(&mut a, &ring(1)).unwrap();
        let mut st2 = st.clone();
        let mut d = crate::store::tests::draft(ReportKind::Accident, Visibility::Group, 50.46);
        d.note = Some("коротко".into());
        st2.add_own_report(&d, &id, NOW).unwrap();
        let mut b = st2.export(&id.author(), Visibility::Group, false, NOW + 1);
        seal_bundle(&mut b, &ring(1)).unwrap();
        let lens: std::collections::BTreeSet<usize> = a
            .sealed
            .iter()
            .chain(b.sealed.iter())
            .map(|s| s.ct.len())
            .collect();
        assert_eq!(lens.len(), 1, "довжини шифротекстів: {lens:?}");
    }

    #[test]
    fn keyring_file_roundtrip_private() {
        let dir = std::env::temp_dir().join(format!("otc-ring-{}", identity::random_u64()));
        let mut r = KeyRing::default();
        r.create("тест", NOW).unwrap();
        r.save(&dir).unwrap();
        r.save(&dir).unwrap(); // перезапис працює
        let back = KeyRing::load(&dir).unwrap();
        assert_eq!(back, r);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(dir.join(KEYRING_FILE))
                .unwrap()
                .permissions();
            assert_eq!(m.mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
