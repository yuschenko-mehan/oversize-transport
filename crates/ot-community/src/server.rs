//! Простий ретранслятор позначок: сервер групи або публічний.
//!
//! * Сервер групи (`Group`) приймає записи «група» й «усім», публічний (`Public`) — лише «усім»; лише з підписом.
//! * Перевіряє підписи, терміни, частоту від одного автора — так само, як клієнт.
//! * Не зберігає IP-адрес і не веде журналу запитів; записи видаляються, щойно минув термін дії.
//! * Записи групи бачить той, хто тримає сервер, тому сервер групи має тримати сама група.
//!   Наскрізне шифрування для групи — наступний крок.
//! * Може працювати без інтернету: на ноутбуці в колоні, телефони підключаються через точку доступу.
//!
//! API: `GET /v1/health`, `POST /v1/items` (тіло — пакет), `GET /v1/items?since=N` → `{next_cursor, bundle}`.
//! Якщо задано пароль, він потрібен для всіх запитів: `Authorization: Bearer <пароль>`.

use crate::report::Visibility;
use crate::store::{ItemKind, ItemSet};
use crate::sync::{Bundle, PullResponse, PushResult};
use ot_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_BODY_BYTES: u64 = 8 * 1024 * 1024;
/// Найбільше записів в одній відповіді.
pub const MAX_PULL_ITEMS: usize = 5_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub seq: u64,
    pub kind: ItemKind,
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Relay {
    pub items: ItemSet,
    pub log: Vec<LogEntry>,
    pub next_seq: u64,
}

impl Relay {
    pub fn ingest(&mut self, b: &Bundle, accept: Visibility, now: i64) -> PushResult {
        self.prune(now);
        if b.check_protocol().is_err() {
            return PushResult {
                rejected: b.len(),
                ..PushResult::default()
            };
        }
        let st = self.items.admit(b, now, accept, &BTreeSet::new());
        for (kind, key) in st.added_keys {
            if kind == ItemKind::Radio {
                // новий профіль автора замінює старий і в журналі
                self.log
                    .retain(|e| !(e.kind == ItemKind::Radio && e.key == key));
            }
            self.next_seq += 1;
            self.log.push(LogEntry {
                seq: self.next_seq,
                kind,
                key,
            });
        }
        PushResult {
            added: st.added,
            duplicate: st.duplicate,
            rejected: st.rejected.len(),
        }
    }

    pub fn since(&self, cursor: u64, now: i64) -> PullResponse {
        let mut b = Bundle::new(now);
        let mut next = cursor;
        for e in self.log.iter().filter(|e| e.seq > cursor) {
            if b.len() >= MAX_PULL_ITEMS {
                break;
            }
            next = e.seq;
            match e.kind {
                ItemKind::Report => {
                    if let Some(r) = self.items.reports.get(&e.key).filter(|r| r.is_active(now)) {
                        b.reports.push(r.clone());
                    }
                }
                ItemKind::Vote => {
                    if let Some(v) = self.items.votes.get(&e.key).filter(|v| v.is_active(now)) {
                        b.votes.push(v.clone());
                    }
                }
                ItemKind::Radio => {
                    if let Some(p) = self.items.radio.get(&e.key).filter(|p| p.is_active(now)) {
                        b.radio.push(p.clone());
                    }
                }
                ItemKind::Comment => {
                    if let Some(c) = self.items.comments.get(&e.key).filter(|c| c.is_active(now)) {
                        b.comments.push(c.clone());
                    }
                }
            }
        }
        PullResponse {
            next_cursor: next,
            bundle: b,
        }
    }

    pub fn prune(&mut self, now: i64) {
        self.items.prune(now);
        let items = &self.items;
        self.log.retain(|e| match e.kind {
            ItemKind::Report => items.reports.contains_key(&e.key),
            ItemKind::Vote => items.votes.contains_key(&e.key),
            ItemKind::Radio => items.radio.contains_key(&e.key),
            ItemKind::Comment => items.comments.contains_key(&e.key),
        });
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct ServeConfig {
    pub listen: String,
    pub state_file: PathBuf,
    /// `Group` для сервера групи, `Public` для публічного ретранслятора.
    pub accept: Visibility,
    pub token: Option<String>,
}

/// Порівняння пароля без витоку часу.
fn token_ok(cfg: &ServeConfig, header: Option<&str>) -> bool {
    let Some(want) = &cfg.token else {
        return true;
    };
    let Some(got) = header.and_then(|h| h.strip_prefix("Bearer ")) else {
        return false;
    };
    let (a, b) = (want.as_bytes(), got.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn json_response(code: u16, v: &impl Serialize) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(v).unwrap_or_else(|_| b"{}".to_vec());
    let mut r = tiny_http::Response::from_data(body).with_status_code(code);
    if let Ok(h) = tiny_http::Header::from_bytes("Content-Type", "application/json; charset=utf-8")
    {
        r.add_header(h);
    }
    r
}

#[derive(Serialize)]
struct Msg<'a> {
    error: &'a str,
}

/// Обробляє один запит. Окремо від мережі — для тестів.
pub fn handle(
    relay: &mut Relay,
    cfg: &ServeConfig,
    method: &str,
    url: &str,
    auth: Option<&str>,
    body: &[u8],
    now: i64,
) -> (u16, serde_json::Value) {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    if path == "/v1/health" {
        return (
            200,
            serde_json::json!({"ok": true, "protocol": crate::sync::BUNDLE_PROTOCOL}),
        );
    }
    if path != "/v1/items" {
        return (404, serde_json::json!({"error": "немає такої адреси"}));
    }
    if !token_ok(cfg, auth) {
        return (401, serde_json::json!({"error": "потрібен пароль групи"}));
    }
    match method {
        "POST" => match serde_json::from_slice::<Bundle>(body) {
            Ok(b) => {
                let r = relay.ingest(&b, cfg.accept, now);
                (200, serde_json::to_value(r).unwrap_or_default())
            }
            Err(_) => (400, serde_json::json!({"error": "очікую пакет JSON"})),
        },
        "GET" => {
            let since = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("since="))
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            relay.prune(now);
            (
                200,
                serde_json::to_value(relay.since(since, now)).unwrap_or_default(),
            )
        }
        _ => (405, serde_json::json!({"error": "метод не підтримується"})),
    }
}

/// Запускає сервер (блокує потік). Стан зберігається після кожного прийнятого пакета.
pub fn serve(cfg: &ServeConfig) -> Result<()> {
    if cfg.accept == Visibility::Private {
        return Err(Error::invalid(
            "сервер не приймає приватних записів: оберіть group або public",
        ));
    }
    if cfg.accept == Visibility::Group && cfg.token.is_none() {
        return Err(Error::invalid(
            "серверу групи потрібен пароль (--token або OT_COMMUNITY_TOKEN)",
        ));
    }
    if let Some(t) = &cfg.token {
        crate::sync::check_token(t)?;
    }
    let mut relay = Relay::load(&cfg.state_file)?;
    let server = tiny_http::Server::http(&cfg.listen)
        .map_err(|e| Error::Unavailable(format!("не вдалося слухати {}: {e}", cfg.listen)))?;
    for mut req in server.incoming_requests() {
        let now = crate::now_unix();
        let method = req.method().as_str().to_uppercase();
        let url = req.url().to_string();
        let auth = req
            .headers()
            .iter()
            .find(|h| h.field.equiv("Authorization"))
            .map(|h| h.value.as_str().to_string());
        let mut body = Vec::new();
        if method == "POST" {
            if req.body_length().is_some_and(|n| n as u64 > MAX_BODY_BYTES) {
                let _ = req.respond(json_response(
                    413,
                    &Msg {
                        error: "пакет завеликий",
                    },
                ));
                continue;
            }
            if req
                .as_reader()
                .take(MAX_BODY_BYTES + 1)
                .read_to_end(&mut body)
                .is_err()
                || body.len() as u64 > MAX_BODY_BYTES
            {
                let _ = req.respond(json_response(
                    413,
                    &Msg {
                        error: "пакет завеликий",
                    },
                ));
                continue;
            }
        }
        let (code, v) = handle(&mut relay, cfg, &method, &url, auth.as_deref(), &body, now);
        if method == "POST" && code == 200 {
            relay.save(&cfg.state_file)?;
        }
        let _ = req.respond(json_response(code, &v));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;
    use crate::kinds::ReportKind;
    use crate::store::tests::draft;
    use crate::store::Store;

    fn cfg(accept: Visibility, token: Option<&str>) -> ServeConfig {
        ServeConfig {
            listen: "127.0.0.1:0".into(),
            state_file: std::env::temp_dir().join("unused.json"),
            accept,
            token: token.map(String::from),
        }
    }

    #[test]
    fn group_relay_needs_token_and_returns_items_since_cursor() {
        let a = Identity::from_secret_bytes([1; 32]);
        let now = 1_700_000_000;
        let mut sa = Store::default();
        sa.add_own_report(
            &draft(ReportKind::Flooding, Visibility::Group, 50.1),
            &a,
            now,
        )
        .unwrap();
        let later = now + 7200;
        let pkt =
            serde_json::to_vec(&sa.export(&a.author(), Visibility::Group, true, later)).unwrap();
        let c = cfg(Visibility::Group, Some("group-secret-123"));
        let mut relay = Relay::default();
        assert_eq!(
            handle(&mut relay, &c, "POST", "/v1/items", None, &pkt, later).0,
            401
        );
        assert_eq!(
            handle(
                &mut relay,
                &c,
                "POST",
                "/v1/items",
                Some("Bearer ні"),
                &pkt,
                later
            )
            .0,
            401
        );
        let (code, v) = handle(
            &mut relay,
            &c,
            "POST",
            "/v1/items",
            Some("Bearer group-secret-123"),
            &pkt,
            later,
        );
        assert_eq!(code, 200);
        assert_eq!(v["added"], 1);
        let (_, v) = handle(
            &mut relay,
            &c,
            "GET",
            "/v1/items?since=0",
            Some("Bearer group-secret-123"),
            &[],
            later,
        );
        let pr: PullResponse = serde_json::from_value(v).unwrap();
        assert_eq!(pr.bundle.reports.len(), 1);
        let (_, v) = handle(
            &mut relay,
            &c,
            "GET",
            &format!("/v1/items?since={}", pr.next_cursor),
            Some("Bearer group-secret-123"),
            &[],
            later,
        );
        let pr2: PullResponse = serde_json::from_value(v).unwrap();
        assert!(pr2.bundle.is_empty());
        // після закінчення терміну запис зникає з сервера
        relay.prune(now + 30 * 86_400);
        assert!(relay.items.reports.is_empty() && relay.log.is_empty());
    }

    #[test]
    fn public_relay_refuses_group_items() {
        let a = Identity::from_secret_bytes([1; 32]);
        let now = 1_700_000_000;
        let mut sa = Store::default();
        sa.add_own_report(
            &draft(ReportKind::Flooding, Visibility::Group, 50.1),
            &a,
            now,
        )
        .unwrap();
        let b = sa.export(&a.author(), Visibility::Group, true, now + 7200);
        let mut relay = Relay::default();
        let r = relay.ingest(&b, Visibility::Public, now + 7200);
        assert_eq!((r.added, r.rejected), (0, 1));
    }

    #[test]
    fn real_http_roundtrip_on_localhost() {
        use crate::sync::{sync_http, SyncTarget};
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let state =
            std::env::temp_dir().join(format!("otc-relay-{}.json", crate::identity::random_u64()));
        let c = ServeConfig {
            listen: format!("127.0.0.1:{port}"),
            state_file: state.clone(),
            accept: Visibility::Group,
            token: Some("kolona-2026-secret".into()),
        };
        std::thread::spawn(move || serve(&c));
        std::thread::sleep(std::time::Duration::from_millis(300));

        let a = Identity::from_secret_bytes([1; 32]);
        let b = Identity::from_secret_bytes([2; 32]);
        let now = crate::now_unix();
        let mut sa = Store::default();
        sa.policy.jitter = false;
        let mut nd = draft(ReportKind::OverheadNet, Visibility::Group, 50.1);
        nd.measures = vec![crate::kinds::Measure::HeightCm(430)];
        sa.add_own_report(&nd, &a, now - 4 * 3600).unwrap();
        let t = SyncTarget {
            url: format!("http://127.0.0.1:{port}"),
            token: Some("kolona-2026-secret".into()),
            audience: Visibility::Group,
        };
        let s1 = sync_http(&mut sa, &a.author(), &t, true, now).unwrap();
        assert_eq!(s1.sent, 1);
        assert_eq!(s1.accepted_by_server, 1, "{s1:?}");
        let mut sb = Store::default();
        let s2 = sync_http(&mut sb, &b.author(), &t, true, now).unwrap();
        assert_eq!(s2.received, 1, "{:?}", s2.rejected_locally);
        assert_eq!(
            sb.scored(&b.author(), now)[0].report.body.kind,
            ReportKind::OverheadNet
        );
        let bad = SyncTarget {
            token: Some("ні".into()),
            ..t
        };
        assert!(sync_http(&mut sb, &b.author(), &bad, true, now).is_err());
        let _ = std::fs::remove_file(state);
    }
}
