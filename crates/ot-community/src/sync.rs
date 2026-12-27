//! Обмін пакетами: файлом (без мережі) або через сервер, коли є зв'язок.
//!
//! * **Файл** — `Bundle` у JSON: передати флешкою, Bluetooth, месенджером. Працює без інтернету.
//! * **Сервер групи** — свій ретранслятор з паролем ([`crate::server`]), приймає записи «своя група» й «усім».
//!   Може працювати й на ноутбуці в колоні через точку доступу, без інтернету.
//! * **Публічний ретранслятор** — лише записи «усім».
//!
//! Клієнт тягне **всі** записи з сервера, а не лише вздовж маршруту: запит за ділянкою видав би, куди їде колона.
//! Пароль і записи групи не йдуть звичайним HTTP поза локальною мережею — лише HTTPS.

use crate::group::{open_bundle, seal_bundle, KeyRing, OpenStats, Sealed};
use crate::radio::RadioProfile;
use crate::report::{Comment, Report, Visibility, Vote};
use crate::store::Store;
use ot_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

pub const BUNDLE_PROTOCOL: &str = "ot-community/1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bundle {
    pub protocol: String,
    pub generated_at: i64,
    #[serde(default)]
    pub reports: Vec<Report>,
    #[serde(default)]
    pub votes: Vec<Vote>,
    #[serde(default)]
    pub radio: Vec<RadioProfile>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    /// Записи своєї групи, запечатані ключем групи ([`crate::group`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sealed: Vec<Sealed>,
}

impl Bundle {
    pub fn new(now: i64) -> Self {
        Self {
            protocol: BUNDLE_PROTOCOL.into(),
            generated_at: now,
            reports: Vec::new(),
            votes: Vec::new(),
            radio: Vec::new(),
            comments: Vec::new(),
            sealed: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.reports.len()
            + self.votes.len()
            + self.radio.len()
            + self.comments.len()
            + self.sealed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        if let Some(d) = path.parent() {
            if !d.as_os_str().is_empty() {
                std::fs::create_dir_all(d)?;
            }
        }
        std::fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }

    pub fn read(path: &Path) -> Result<Self> {
        let meta = std::fs::metadata(path)?;
        if meta.len() > 32 * 1024 * 1024 {
            return Err(Error::invalid("файл пакета завеликий (понад 32 МБ)"));
        }
        let b: Bundle = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        b.check_protocol()?;
        Ok(b)
    }

    pub fn check_protocol(&self) -> Result<()> {
        if self.protocol != BUNDLE_PROTOCOL {
            return Err(Error::invalid(format!(
                "невідомий формат пакета '{}'",
                self.protocol
            )));
        }
        Ok(())
    }
}

/// Куди синхронізуватися.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncTarget {
    /// Наприклад `https://relay.example.org` або `http://192.168.1.10:8787` у локальній мережі колони.
    pub url: String,
    /// Пароль сервера групи.
    pub token: Option<String>,
    /// Канал: `Group` — сервер групи (записи «група» й «усім»), `Public` — публічний (лише «усім»).
    pub audience: Visibility,
}

/// Чи адреса в локальній мережі (тоді дозволено звичайний HTTP).
fn is_local_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    if h == "localhost" {
        return true;
    }
    match h.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback(),
        Err(_) => false,
    }
}

/// Пароль групи: 12–128 видимих ASCII-символів (він іде в заголовку HTTP).
pub fn check_token(t: &str) -> Result<()> {
    if !(12..=128).contains(&t.len()) || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::invalid(
            "пароль групи: 12–128 латинських літер, цифр і знаків без пробілів",
        ));
    }
    Ok(())
}

impl SyncTarget {
    pub fn base(&self) -> Result<String> {
        if let Some(t) = &self.token {
            check_token(t)?;
        }
        let u = self.url.trim().trim_end_matches('/');
        if let Some(rest) = u.strip_prefix("http://") {
            let host_port = rest.split('/').next().unwrap_or("");
            let host = match host_port.rfind(':') {
                Some(i) if !host_port.ends_with(']') => &host_port[..i],
                _ => host_port,
            };
            if !is_local_host(host) {
                return Err(Error::invalid(
                    "звичайний HTTP дозволено лише в локальній мережі; для інтернету — https://",
                ));
            }
        } else if !u.starts_with("https://") {
            return Err(Error::invalid(
                "адреса сервера має починатися з https:// (або http:// у локальній мережі)",
            ));
        }
        if self.audience == Visibility::Private {
            return Err(Error::invalid("приватні записи нікуди не відправляються"));
        }
        Ok(u.to_string())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PushResult {
    pub added: usize,
    pub duplicate: usize,
    pub rejected: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PullResponse {
    pub next_cursor: u64,
    pub bundle: Bundle,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyncSummary {
    pub sent: usize,
    pub accepted_by_server: usize,
    pub received: usize,
    pub rejected_locally: Vec<String>,
    /// Скільки відправлених записів запечатано ключем групи.
    pub sealed_sent: usize,
    /// Що сталося з отриманими запечатаними записами.
    pub opened: OpenStats,
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into()
}

fn net_err(what: &str, e: ureq::Error) -> Error {
    match e {
        ureq::Error::StatusCode(401) | ureq::Error::StatusCode(403) => {
            Error::Unavailable(format!("{what}: сервер не прийняв пароль"))
        }
        e => Error::Unavailable(format!("{what}: {e}")),
    }
}

/// Записи групи для відправлення: запечатані, якщо на пристрої є ключ групи.
/// Публічному каналу нічого не запечатується (там лише записи «усім»).
pub fn outgoing(
    store: &Store,
    me: &str,
    audience: Visibility,
    forward: bool,
    ring: Option<&KeyRing>,
    now: i64,
) -> Result<(Bundle, usize)> {
    let mut b = store.export(me, audience, forward, now);
    let sealed = match ring.filter(|r| r.active().is_some()) {
        Some(r) if audience == Visibility::Group => seal_bundle(&mut b, r)?,
        _ => 0,
    };
    Ok((b, sealed))
}

/// Приймає пакет: спершу розшифровує запечатане відомими ключами, потім звичайна перевірка.
pub fn incoming(
    store: &mut Store,
    mut b: Bundle,
    channel: Visibility,
    ring: Option<&KeyRing>,
    now: i64,
) -> (crate::store::MergeStats, OpenStats) {
    let os = match ring {
        Some(r) => open_bundle(&mut b, r, now),
        None => {
            let unknown = b.sealed.len();
            b.sealed.clear();
            OpenStats {
                unknown_key: unknown,
                ..OpenStats::default()
            }
        }
    };
    (store.import(&b, channel, now), os)
}

/// Відправляє свої записи (і, якщо `forward`, чужі) та забирає нові. Без зв'язку — помилка, дані лишаються локально.
/// З ключем групи (`ring`) записи «своя група» йдуть на сервер лише запечатаними.
pub fn sync_http(
    store: &mut Store,
    me: &str,
    t: &SyncTarget,
    forward: bool,
    ring: Option<&KeyRing>,
    now: i64,
) -> Result<SyncSummary> {
    let base = t.base()?;
    let agent = agent();
    let auth = t.token.as_ref().map(|k| format!("Bearer {k}"));
    let mut sum = SyncSummary::default();

    let (out, sealed) = outgoing(store, me, t.audience, forward, ring, now)?;
    sum.sealed_sent = sealed;
    if !out.is_empty() {
        let mut req = agent.post(format!("{base}/v1/items"));
        if let Some(a) = &auth {
            req = req.header("Authorization", a);
        }
        let mut resp = req
            .send_json(&out)
            .map_err(|e| net_err("відправлення", e))?;
        let pr: PushResult = resp
            .body_mut()
            .read_json()
            .map_err(|e| net_err("відповідь сервера", e))?;
        sum.sent = out.len();
        sum.accepted_by_server = pr.added + pr.duplicate;
    }

    let cursor = store.cursors.get(&base).copied().unwrap_or(0);
    let mut req = agent.get(format!("{base}/v1/items?since={cursor}"));
    if let Some(a) = &auth {
        req = req.header("Authorization", a);
    }
    let mut resp = req.call().map_err(|e| net_err("отримання", e))?;
    let pull: PullResponse = resp
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_json()
        .map_err(|e| net_err("відповідь сервера", e))?;
    pull.bundle.check_protocol()?;
    let (st, os) = incoming(store, pull.bundle, t.audience, ring, now);
    sum.received = st.added;
    sum.rejected_locally = st.rejected;
    sum.opened = os;
    store.cursors.insert(base, pull.next_cursor);
    Ok(sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(url: &str) -> SyncTarget {
        SyncTarget {
            url: url.into(),
            token: None,
            audience: Visibility::Group,
        }
    }

    #[test]
    fn plain_http_only_on_local_network() {
        assert!(t("http://127.0.0.1:8787").base().is_ok());
        assert!(t("http://192.168.1.10:8787/").base().is_ok());
        assert!(t("http://localhost:8787").base().is_ok());
        assert!(t("https://relay.example.org").base().is_ok());
        assert!(t("http://relay.example.org").base().is_err());
        assert!(t("http://8.8.8.8:80").base().is_err());
        assert!(t("ftp://x").base().is_err());
        let mut p = t("https://relay.example.org");
        p.audience = Visibility::Private;
        assert!(p.base().is_err());
    }

    #[test]
    fn bundle_protocol_checked() {
        let mut b = Bundle::new(0);
        assert!(b.check_protocol().is_ok());
        b.protocol = "other".into();
        assert!(b.check_protocol().is_err());
    }
}
