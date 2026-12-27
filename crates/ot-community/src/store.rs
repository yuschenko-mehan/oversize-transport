//! Локальне сховище: усе працює без зв'язку.
//!
//! Один файл `store.json` у теці спільноти (запис через тимчасовий файл і перейменування) і ключ `identity.key`.
//! Об'єднання пакетів — множина підписаних записів: той самий пакет можна отримати двічі, з будь-якого джерела
//! й у будь-якому порядку — результат однаковий.

use crate::identity::{random_u64, Identity};
use crate::kinds::ReportKind;
use crate::privacy::{compose_comment, compose_report, compose_vote, Draft, SharingPolicy};
use crate::radio::RadioProfile;
use crate::report::{Body, Comment, Report, Signed, Verdict, Visibility, Vote};
use crate::sync::Bundle;
use crate::trust::{confidence, within_rate, TrustBook, RATE_PER_DAY};
use ot_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Найбільше записів в одному пакеті.
pub const MAX_BUNDLE_ITEMS: usize = 5_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemSet {
    pub reports: BTreeMap<String, Report>,
    pub votes: BTreeMap<String, Vote>,
    /// Автор → його найновіший профіль рації.
    pub radio: BTreeMap<String, RadioProfile>,
    /// Обговорення позначок.
    pub comments: BTreeMap<String, Comment>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeStats {
    pub added: usize,
    pub duplicate: usize,
    /// Причини відмов (без вмісту записів).
    pub rejected: Vec<String>,
    /// Ідентифікатори доданих записів (для журналу сервера); для профілів — ключ автора.
    pub added_keys: Vec<(ItemKind, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Report,
    Vote,
    Radio,
    Comment,
    /// Запечатаний запис групи (лише на сервері: вміст невідомий).
    Sealed,
}

/// `channel` — яким каналом прийшов запис: через канал групи можуть іти записи «група» й «усім»,
/// через публічний — лише «усім».
fn reject<B: Body>(
    s: &Signed<B>,
    now: i64,
    channel: Visibility,
    blocked: &BTreeSet<String>,
) -> Option<String> {
    if let Err(e) = s.check(now) {
        return Some(e.to_string());
    }
    if !s.is_active(now) {
        return Some("термін дії минув".into());
    }
    if s.body.visibility() == Visibility::Private {
        return Some("приватний запис не мав потрапити в пакет".into());
    }
    if s.body.visibility() < channel {
        return Some("запис для своєї групи не можна поширювати цим каналом".into());
    }
    if blocked.contains(s.body.author()) {
        return Some("автор заблокований".into());
    }
    None
}

impl ItemSet {
    /// Приймає пакет: перевіряє підписи, правдоподібність, видимість, частоту від одного автора.
    pub fn admit(
        &mut self,
        b: &Bundle,
        now: i64,
        channel: Visibility,
        blocked: &BTreeSet<String>,
    ) -> MergeStats {
        let mut st = MergeStats::default();
        if b.len() > MAX_BUNDLE_ITEMS {
            st.rejected
                .push(format!("пакет більший за {MAX_BUNDLE_ITEMS} записів"));
            return st;
        }
        for r in &b.reports {
            if self.reports.contains_key(&r.id) {
                st.duplicate += 1;
                continue;
            }
            if let Some(why) = reject(r, now, channel, blocked) {
                st.rejected
                    .push(format!("позначка {}: {why}", short(&r.id)));
                continue;
            }
            let times: Vec<i64> = self
                .reports
                .values()
                .filter(|x| x.body.author == r.body.author)
                .map(|x| x.body.created_at)
                .collect();
            if !within_rate(&times, r.body.created_at) {
                st.rejected.push(format!(
                    "позначка {}: автор перевищив ліміт частоти",
                    short(&r.id)
                ));
                continue;
            }
            self.reports.insert(r.id.clone(), r.clone());
            st.added += 1;
            st.added_keys.push((ItemKind::Report, r.id.clone()));
        }
        for v in &b.votes {
            if self.votes.contains_key(&v.id) {
                st.duplicate += 1;
                continue;
            }
            if let Some(why) = reject(v, now, channel, blocked) {
                st.rejected.push(format!("голос {}: {why}", short(&v.id)));
                continue;
            }
            let day = self
                .votes
                .values()
                .filter(|x| {
                    x.body.author == v.body.author && (x.body.at - v.body.at).abs() < 86_400
                })
                .count();
            if day >= 3 * RATE_PER_DAY {
                st.rejected.push(format!(
                    "голос {}: автор перевищив ліміт частоти",
                    short(&v.id)
                ));
                continue;
            }
            self.votes.insert(v.id.clone(), v.clone());
            st.added += 1;
            st.added_keys.push((ItemKind::Vote, v.id.clone()));
        }
        for c in &b.comments {
            if self.comments.contains_key(&c.id) {
                st.duplicate += 1;
                continue;
            }
            if let Some(why) = reject(c, now, channel, blocked) {
                st.rejected
                    .push(format!("коментар {}: {why}", short(&c.id)));
                continue;
            }
            let day = self
                .comments
                .values()
                .filter(|x| {
                    x.body.author == c.body.author && (x.body.at - c.body.at).abs() < 86_400
                })
                .count();
            if day >= 3 * RATE_PER_DAY {
                st.rejected.push(format!(
                    "коментар {}: автор перевищив ліміт частоти",
                    short(&c.id)
                ));
                continue;
            }
            self.comments.insert(c.id.clone(), c.clone());
            st.added += 1;
            st.added_keys.push((ItemKind::Comment, c.id.clone()));
        }
        for p in &b.radio {
            match self.radio.get(&p.body.author) {
                Some(old) if old.id == p.id => {
                    st.duplicate += 1;
                    continue;
                }
                Some(old) if old.body.updated_at >= p.body.updated_at => {
                    st.duplicate += 1;
                    continue;
                }
                _ => {}
            }
            if let Some(why) = reject(p, now, channel, blocked) {
                st.rejected
                    .push(format!("профіль рації {}: {why}", short(&p.id)));
                continue;
            }
            self.radio.insert(p.body.author.clone(), p.clone());
            st.added += 1;
            st.added_keys.push((ItemKind::Radio, p.body.author.clone()));
        }
        st
    }

    /// Прибирає записи, чий термін дії минув.
    pub fn prune(&mut self, now: i64) -> usize {
        let count = |s: &Self| s.reports.len() + s.votes.len() + s.radio.len() + s.comments.len();
        let before = count(self);
        self.reports.retain(|_, r| r.is_active(now));
        self.votes.retain(|_, v| v.is_active(now));
        self.radio.retain(|_, p| p.is_active(now));
        self.comments.retain(|_, c| c.is_active(now));
        before - count(self)
    }

    pub fn votes_for(&self, report_id: &str) -> Vec<&Vote> {
        self.votes
            .values()
            .filter(|v| v.body.report_id == report_id)
            .collect()
    }

    /// Обговорення позначки за часом.
    pub fn comments_for(&self, report_id: &str) -> Vec<&Comment> {
        let mut v: Vec<&Comment> = self
            .comments
            .values()
            .filter(|c| c.body.report_id == report_id)
            .collect();
        v.sort_by(|a, b| a.body.at.cmp(&b.body.at).then(a.id.cmp(&b.id)));
        v
    }
}

pub(crate) fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// Позначка з порахованою впевненістю.
#[derive(Clone, Debug)]
pub struct Scored<'a> {
    pub report: &'a Report,
    pub confidence: f64,
    pub confirms: usize,
    pub refutes: usize,
    pub mine: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub items: ItemSet,
    /// Власні записи до відправлення: ідентифікатор (для профілю — мій ключ) → коли можна відправити.
    pub outbox: BTreeMap<String, i64>,
    pub trust: TrustBook,
    pub policy: SharingPolicy,
    /// Адреса сервера → курсор останнього отриманого запису.
    pub cursors: BTreeMap<String, u64>,
}

pub const STORE_FILE: &str = "store.json";
pub const KEY_FILE: &str = "identity.key";

impl Store {
    pub fn load(dir: &Path) -> Result<Self> {
        let p = dir.join(STORE_FILE);
        if !p.exists() {
            return Ok(Self::default());
        }
        Ok(serde_json::from_str(&std::fs::read_to_string(p)?)?)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{STORE_FILE}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, dir.join(STORE_FILE))?;
        Ok(())
    }

    /// Скільки моїх публічних записів створено за останню добу.
    fn own_public_last_day(&self, me: &str, now: i64) -> usize {
        let r = self
            .items
            .reports
            .values()
            .filter(|r| r.body.author == me && r.body.visibility == Visibility::Public)
            .filter(|r| now - r.body.created_at < 86_400)
            .count();
        let v = self
            .items
            .votes
            .values()
            .filter(|v| v.body.author == me && v.body.visibility == Visibility::Public)
            .filter(|v| now - v.body.at < 86_400)
            .count();
        r + v
    }

    /// Нова власна позначка. Повертає її й пояснення, якщо видимість знижено.
    pub fn add_own_report(
        &mut self,
        d: &Draft,
        who: &Identity,
        now: i64,
    ) -> Result<(Report, Option<String>)> {
        let mut d = d.clone();
        let mut notice = None;
        if d.visibility.unwrap_or(self.policy.default_visibility) == Visibility::Public
            && self.own_public_last_day(&who.author(), now)
                >= self.policy.max_public_per_day as usize
        {
            d.visibility = Some(Visibility::Group);
            notice = Some(format!(
                "за добу вже {} публічних записів — це схоже на трек; поширюю лише своїй групі",
                self.policy.max_public_per_day
            ));
        }
        let c = compose_report(&d, who, &self.policy, now, random_u64())?;
        if c.report.body.visibility != Visibility::Private {
            self.outbox.insert(c.report.id.clone(), c.publish_after);
        }
        self.items
            .reports
            .insert(c.report.id.clone(), c.report.clone());
        Ok((c.report, c.notice.or(notice)))
    }

    /// Мій голос на місці. Змінює довіру до автора позначки.
    pub fn vote(
        &mut self,
        report_id: &str,
        verdict: Verdict,
        who: &Identity,
        visibility: Option<Visibility>,
        now: i64,
    ) -> Result<(Vote, Option<String>)> {
        let report = self.find_report(report_id)?.clone();
        let mut vis = visibility;
        let mut notice = None;
        if vis.unwrap_or(self.policy.default_visibility) == Visibility::Public
            && self.own_public_last_day(&who.author(), now)
                >= self.policy.max_public_per_day as usize
        {
            vis = Some(Visibility::Group);
            notice =
                Some("добовий ліміт публічних записів вичерпано; голос лише для групи".to_string());
        }
        let (vote, after, n) =
            compose_vote(&report, verdict, who, &self.policy, vis, now, random_u64())?;
        self.trust
            .learn_from_own_vote(&report.body.author, verdict, &who.author());
        if vote.body.visibility != Visibility::Private {
            self.outbox.insert(vote.id.clone(), after);
        }
        self.items.votes.insert(vote.id.clone(), vote.clone());
        Ok((vote, n.or(notice)))
    }

    /// Мій коментар в обговоренні позначки.
    pub fn comment(
        &mut self,
        report_id: &str,
        text: &str,
        who: &Identity,
        visibility: Option<Visibility>,
        now: i64,
    ) -> Result<(Comment, Option<String>)> {
        let report = self.find_report(report_id)?.clone();
        let (c, after, notice) = compose_comment(
            &report,
            text,
            who,
            &self.policy,
            visibility,
            now,
            random_u64(),
        )?;
        if c.body.visibility != Visibility::Private {
            self.outbox.insert(c.id.clone(), after);
        }
        self.items.comments.insert(c.id.clone(), c.clone());
        Ok((c, notice))
    }

    /// Мій профіль рації (замінює попередній).
    pub fn set_own_radio(&mut self, p: RadioProfile, now: i64) {
        let me = p.body.author.clone();
        if p.body.visibility == Visibility::Private {
            self.outbox.remove(&me);
        } else {
            self.outbox.insert(me.clone(), now);
        }
        self.items.radio.insert(me, p);
    }

    /// Пошук позначки за початком ідентифікатора (від 6 символів).
    pub fn find_report(&self, prefix: &str) -> Result<&Report> {
        if prefix.len() < 6 {
            return Err(Error::invalid(
                "вкажіть щонайменше 6 перших символів ідентифікатора",
            ));
        }
        let mut it = self
            .items
            .reports
            .range(prefix.to_string()..)
            .take_while(|(k, _)| k.starts_with(prefix));
        match (it.next(), it.next()) {
            (Some((_, r)), None) => Ok(r),
            (None, _) => Err(Error::NotFound(format!("позначка {prefix}"))),
            _ => Err(Error::invalid(format!(
                "кілька позначок починаються з {prefix}"
            ))),
        }
    }

    /// Чинні позначки з впевненістю, від найвпевненіших.
    pub fn scored(&self, me: &str, now: i64) -> Vec<Scored<'_>> {
        let mut out: Vec<Scored> = self
            .items
            .reports
            .values()
            .filter(|r| r.is_active(now))
            .map(|r| {
                let votes = self.items.votes_for(&r.id);
                let confirms = votes
                    .iter()
                    .filter(|v| v.body.verdict == Verdict::Confirm)
                    .count();
                Scored {
                    confidence: confidence(r, &votes, &self.trust, me, now),
                    confirms,
                    refutes: votes.len() - confirms,
                    mine: r.body.author == me,
                    report: r,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.confidence
                .total_cmp(&a.confidence)
                .then(a.report.id.cmp(&b.report.id))
        });
        out
    }

    /// Пакет для каналу `audience` (`Group` — своя група, `Public` — усі): мої записи, чия затримка минула,
    /// і (якщо `forward`) чинні записи інших водіїв. Публічному каналу йдуть лише записи «усім».
    pub fn export(&self, me: &str, audience: Visibility, forward: bool, now: i64) -> Bundle {
        let mine_due = |author: &str, key: &str| {
            author == me && self.outbox.get(key).is_some_and(|t| *t <= now)
        };
        let ok = |author: &str, key: &str, vis: Visibility, active: bool| {
            active
                && vis != Visibility::Private
                && vis >= audience
                && !self.trust.blocked.contains(author)
                && (mine_due(author, key) || (forward && author != me))
        };
        let mut b = Bundle::new(now);
        b.reports = self
            .items
            .reports
            .values()
            .filter(|r| ok(&r.body.author, &r.id, r.body.visibility, r.is_active(now)))
            .cloned()
            .collect();
        b.votes = self
            .items
            .votes
            .values()
            .filter(|v| ok(&v.body.author, &v.id, v.body.visibility, v.is_active(now)))
            .cloned()
            .collect();
        b.comments = self
            .items
            .comments
            .values()
            .filter(|c| ok(&c.body.author, &c.id, c.body.visibility, c.is_active(now)))
            .cloned()
            .collect();
        b.radio = self
            .items
            .radio
            .values()
            .filter(|p| {
                ok(
                    &p.body.author,
                    &p.body.author,
                    p.body.visibility,
                    p.is_active(now),
                )
            })
            .cloned()
            .collect();
        b
    }

    /// Приймає чужий пакет.
    pub fn import(&mut self, b: &Bundle, channel: Visibility, now: i64) -> MergeStats {
        let blocked = self.trust.blocked.clone();
        self.items.admit(b, now, channel, &blocked)
    }

    pub fn prune(&mut self, now: i64) -> usize {
        let n = self.items.prune(now);
        let items = &self.items;
        self.outbox.retain(|k, _| {
            items.reports.contains_key(k)
                || items.votes.contains_key(k)
                || items.radio.contains_key(k)
                || items.comments.contains_key(k)
        });
        n
    }

    /// Підрахунок для звіту: скільки позначок кожного виду.
    pub fn counts(&self, now: i64) -> BTreeMap<ReportKind, usize> {
        let mut m = BTreeMap::new();
        for r in self.items.reports.values().filter(|r| r.is_active(now)) {
            *m.entry(r.body.kind).or_insert(0) += 1;
        }
        m
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ot_core::LatLon;

    pub fn draft(kind: ReportKind, vis: Visibility, lat: f64) -> Draft {
        Draft {
            kind,
            at: LatLon::new(lat, 30.5),
            accuracy_m: 10,
            measures: vec![],
            note: None,
            ttl_s: None,
            visibility: Some(vis),
        }
    }

    #[test]
    fn private_reports_never_exported_and_delay_respected() {
        let me = Identity::from_secret_bytes([1; 32]);
        let mut s = Store::default();
        let now = 1_700_000_000;
        s.add_own_report(
            &draft(ReportKind::Accident, Visibility::Private, 50.1),
            &me,
            now,
        )
        .unwrap();
        s.add_own_report(
            &draft(ReportKind::Obstacle, Visibility::Group, 50.2),
            &me,
            now,
        )
        .unwrap();
        assert_eq!(
            s.export(&me.author(), Visibility::Public, true, now)
                .reports
                .len(),
            0
        );
        let later = now + 3 * 3600;
        let b = s.export(&me.author(), Visibility::Group, true, later);
        assert_eq!(b.reports.len(), 1);
        assert_eq!(b.reports[0].body.kind, ReportKind::Obstacle);
        // групова позначка не йде публічному серверу
        assert_eq!(
            s.export(&me.author(), Visibility::Public, true, later)
                .reports
                .len(),
            0
        );
    }

    #[test]
    fn exchange_between_two_devices_offline() {
        let a = Identity::from_secret_bytes([1; 32]);
        let b = Identity::from_secret_bytes([2; 32]);
        let now = 1_700_000_000;
        let mut sa = Store::default();
        let mut sb = Store::default();
        let (r, _) = sa
            .add_own_report(
                &draft(ReportKind::RoadClosed, Visibility::Group, 50.3),
                &a,
                now,
            )
            .unwrap();
        let t = now + 3600;
        let pkt = sa.export(&a.author(), Visibility::Group, true, t);
        // пакет через файл
        let json = serde_json::to_string(&pkt).unwrap();
        let pkt: Bundle = serde_json::from_str(&json).unwrap();
        let st = sb.import(&pkt, Visibility::Group, t);
        assert_eq!(st.added, 1, "{:?}", st.rejected);
        assert_eq!(sb.import(&pkt, Visibility::Group, t).duplicate, 1);
        // Б підтверджує, А отримує голос
        sb.vote(&r.id[..8], Verdict::Confirm, &b, Some(Visibility::Group), t)
            .unwrap();
        let back = sb.export(&b.author(), Visibility::Group, false, t + 3600);
        assert_eq!(back.votes.len(), 1);
        assert_eq!(back.reports.len(), 0, "без пересилання чужих позначок");
        sa.import(&back, Visibility::Group, t + 3600);
        let sc = sa.scored(&a.author(), t + 3600);
        assert_eq!(sc[0].confirms, 1);

        // обговорення: Б пише коментар, А його отримує; коментар з координатами не приймається
        assert!(sb
            .comment(
                &r.id[..8],
                "стою на 50.3012, 30.5011",
                &b,
                Some(Visibility::Group),
                t
            )
            .is_err());
        sb.comment(
            &r.id[..8],
            "Закрито до вечора, об'їзд через село праворуч",
            &b,
            Some(Visibility::Public),
            t,
        )
        .unwrap();
        let c = sb.items.comments.values().next().unwrap();
        assert_eq!(c.body.visibility, Visibility::Group, "не ширше за позначку");
        let pkt = sb.export(&b.author(), Visibility::Group, false, t + 7200);
        assert_eq!(pkt.comments.len(), 1);
        sa.import(&pkt, Visibility::Group, t + 7200);
        assert_eq!(sa.items.comments_for(&r.id).len(), 1);
    }

    #[test]
    fn rejects_forged_blocked_private_and_flood() {
        let a = Identity::from_secret_bytes([1; 32]);
        let spam = Identity::from_secret_bytes([2; 32]);
        let now = 1_700_000_000;
        let mut src = Store::default();
        for i in 0..10 {
            src.add_own_report(
                &draft(
                    ReportKind::Obstacle,
                    Visibility::Group,
                    50.0 + i as f64 * 0.1,
                ),
                &spam,
                now,
            )
            .unwrap();
        }
        let mut pkt = src.export(&spam.author(), Visibility::Group, true, now + 7200);
        assert_eq!(pkt.reports.len(), 10);
        let mut forged = pkt.reports[0].clone();
        forged.body.lat_e6 += 5;
        pkt.reports.insert(0, forged);
        let mut dst = Store::default();
        let st = dst.import(&pkt, Visibility::Group, now + 7200);
        assert_eq!(st.added, crate::trust::RATE_PER_HOUR, "{:?}", st.rejected);
        assert!(st.rejected.iter().any(|r| r.contains("ліміт")));
        assert!(st
            .rejected
            .iter()
            .any(|r| r.contains("ідентифікатор") || r.contains("підпис")));

        let mut dst = Store::default();
        dst.trust.blocked.insert(spam.author());
        assert_eq!(dst.import(&pkt, Visibility::Group, now + 7200).added, 0);

        // приватна позначка в чужому пакеті відкидається
        let mut s2 = Store::default();
        let (p, _) = s2
            .add_own_report(
                &draft(ReportKind::Accident, Visibility::Private, 50.0),
                &a,
                now,
            )
            .unwrap();
        let mut pkt2 = Bundle::new(now);
        pkt2.reports.push(p);
        assert_eq!(
            Store::default()
                .import(&pkt2, Visibility::Public, now)
                .added,
            0
        );
    }

    #[test]
    fn public_daily_cap_and_store_file() {
        let me = Identity::from_secret_bytes([1; 32]);
        let mut s = Store::default();
        s.policy.public_consent = true;
        s.policy.max_public_per_day = 2;
        let now = 1_700_000_000;
        let mut vis = Vec::new();
        for i in 0..3 {
            let (r, _) = s
                .add_own_report(
                    &draft(ReportKind::Accident, Visibility::Public, 50.0 + i as f64),
                    &me,
                    now,
                )
                .unwrap();
            vis.push(r.body.visibility);
        }
        assert_eq!(
            vis,
            vec![Visibility::Public, Visibility::Public, Visibility::Group]
        );
        let dir = std::env::temp_dir().join(format!("otc-store-{}", random_u64()));
        s.save(&dir).unwrap();
        let back = Store::load(&dir).unwrap();
        assert_eq!(back, s);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(s.find_report("abc").is_err());
    }
}
