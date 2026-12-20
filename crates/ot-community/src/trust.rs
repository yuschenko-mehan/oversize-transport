//! Довіра до авторів і впевненість у позначці.
//!
//! Захист від фальшивих позначок:
//! * без справжнього підпису позначка відкидається;
//! * незнайомий ключ важить мало (0,25), знайомий водій — 0,8, власна позначка — 1;
//! * голоси рахуються лише від різних ключів і зважуються довірою до них;
//! * коли сам водій на місці спростовує позначку, довіра до її автора падає (і зростає, коли підтверджує);
//! * заблоковані ключі ігноруються повністю;
//! * частота позначок від одного ключа обмежена ([`RATE_PER_HOUR`], [`RATE_PER_DAY`]);
//! * позначки лише попереджають і не змінюють маршрут — навіть «впевнена» фальшивка не поведе колону в пастку.

use crate::report::{Report, Verdict, Vote};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const RATE_PER_HOUR: usize = 6;
pub const RATE_PER_DAY: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    pub confirmed: u32,
    pub refuted: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrustBook {
    /// Ключ → як я назвав цього водія (колега, знайомий диспетчер).
    pub contacts: BTreeMap<String, String>,
    pub blocked: BTreeSet<String>,
    /// Що я сам бачив на місці щодо позначок цього автора.
    pub history: BTreeMap<String, History>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Own,
    Contact,
    Unknown,
    Blocked,
}

impl TrustBook {
    pub fn standing(&self, author: &str, me: &str) -> Standing {
        if author == me {
            Standing::Own
        } else if self.blocked.contains(author) {
            Standing::Blocked
        } else if self.contacts.contains_key(author) {
            Standing::Contact
        } else {
            Standing::Unknown
        }
    }

    /// Вага автора від 0 до 1.
    pub fn weight(&self, author: &str, me: &str) -> f64 {
        let h = self.history.get(author).cloned().unwrap_or_default();
        let base = match self.standing(author, me) {
            Standing::Own => return 1.0,
            Standing::Blocked => return 0.0,
            Standing::Contact => 0.8,
            Standing::Unknown => 0.25,
        };
        (base + 0.05 * h.confirmed as f64 - 0.15 * h.refuted as f64).clamp(0.05, 0.9)
    }

    /// Мій голос на місці змінює довіру до автора позначки.
    pub fn learn_from_own_vote(&mut self, report_author: &str, verdict: Verdict, me: &str) {
        if report_author == me {
            return;
        }
        let h = self.history.entry(report_author.to_string()).or_default();
        match verdict {
            Verdict::Confirm => h.confirmed += 1,
            Verdict::Refute => h.refuted += 1,
        }
    }
}

/// Впевненість у позначці від 0 до 1 на момент `now`.
///
/// Підозрілий предмет голоси не приховують: його впевненість не нижча за 0,5, доки діє позначка.
pub fn confidence(report: &Report, votes: &[&Vote], book: &TrustBook, me: &str, now: i64) -> f64 {
    let author = &report.body.author;
    let mut c = book.weight(author, me);
    if c == 0.0 {
        return 0.0;
    }
    // останній голос кожного ключа, крім автора
    let mut last: BTreeMap<&str, &Vote> = BTreeMap::new();
    for v in votes {
        if v.body.report_id != report.id || v.body.author == *author {
            continue;
        }
        let e = last.entry(v.body.author.as_str()).or_insert(v);
        if v.body.at > e.body.at {
            *e = v;
        }
    }
    let mut own_refute = false;
    // спершу підтвердження, потім спростування — результат не залежить від порядку надходження
    let mut ordered: Vec<&&Vote> = last.values().collect();
    ordered.sort_by_key(|v| (v.body.verdict == Verdict::Refute, v.body.author.clone()));
    for v in ordered {
        let w = book.weight(&v.body.author, me);
        match v.body.verdict {
            Verdict::Confirm => c += w * 0.5 * (1.0 - c),
            Verdict::Refute => {
                c -= w * 0.6 * c;
                if v.body.author == me {
                    own_refute = true;
                }
            }
        }
    }
    if own_refute {
        c *= 0.1;
    }
    // старіння: до кінця терміну дії впевненість зменшується вдвічі
    let life = (report.body.expires_at - report.body.created_at).max(1) as f64;
    let age = (now - report.body.created_at)
        .clamp(0, report.body.expires_at - report.body.created_at) as f64;
    c *= 1.0 - 0.5 * age / life;
    if !report.body.kind.refutable() && report.is_active(now) {
        c = c.max(0.5);
    }
    c.clamp(0.0, 1.0)
}

/// Чи не перевищить нова позначка автора ліміт частоти. `existing` — часи створення його інших позначок.
pub fn within_rate(existing: &[i64], created_at: i64) -> bool {
    let hour = existing
        .iter()
        .filter(|t| (created_at - **t).abs() < 3600)
        .count();
    let day = existing
        .iter()
        .filter(|t| (created_at - **t).abs() < 86_400)
        .count();
    hour < RATE_PER_HOUR && day < RATE_PER_DAY
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;
    use crate::kinds::ReportKind;
    use crate::report::tests::body;
    use crate::report::{Visibility, VoteBody, PROTOCOL_VERSION};
    use ot_core::LatLon;

    fn vote(who: &Identity, r: &Report, verdict: Verdict, at: i64) -> Vote {
        Vote::sign(
            VoteBody {
                v: PROTOCOL_VERSION,
                report_id: r.id.clone(),
                verdict,
                at,
                expires_at: r.body.expires_at,
                visibility: Visibility::Public,
                author: who.author(),
            },
            who,
        )
        .unwrap()
    }

    #[test]
    fn unknown_author_low_confirmations_raise() {
        let me = Identity::from_secret_bytes([1; 32]);
        let stranger = Identity::from_secret_bytes([2; 32]);
        let r = Report::sign(
            body(&stranger, ReportKind::Obstacle, LatLon::new(50.0, 30.0), 0),
            &stranger,
        )
        .unwrap();
        let book = TrustBook::default();
        let c0 = confidence(&r, &[], &book, &me.author(), 0);
        assert!((c0 - 0.25).abs() < 1e-9);
        let a = Identity::from_secret_bytes([3; 32]);
        let b = Identity::from_secret_bytes([4; 32]);
        let va = vote(&a, &r, Verdict::Confirm, 10);
        let vb = vote(&b, &r, Verdict::Confirm, 10);
        let c2 = confidence(&r, &[&va, &vb], &book, &me.author(), 0);
        assert!(c2 > c0);
        // повтор голосу того самого ключа не додає ваги
        let va2 = vote(&a, &r, Verdict::Confirm, 20);
        let c3 = confidence(&r, &[&va, &va2, &vb], &book, &me.author(), 0);
        assert!((c3 - c2).abs() < 1e-9);
        // автор не може голосувати за свою позначку
        let self_vote = vote(&stranger, &r, Verdict::Confirm, 10);
        assert!((confidence(&r, &[&self_vote], &book, &me.author(), 0) - c0).abs() < 1e-9);
    }

    #[test]
    fn own_refute_hides_and_lowers_author_trust() {
        let me = Identity::from_secret_bytes([1; 32]);
        let liar = Identity::from_secret_bytes([2; 32]);
        let r = Report::sign(
            body(&liar, ReportKind::RoadClosed, LatLon::new(50.0, 30.0), 0),
            &liar,
        )
        .unwrap();
        let mut book = TrustBook::default();
        let mine = vote(&me, &r, Verdict::Refute, 5);
        assert!(confidence(&r, &[&mine], &book, &me.author(), 0) < 0.05);
        let before = book.weight(&liar.author(), &me.author());
        book.learn_from_own_vote(&liar.author(), Verdict::Refute, &me.author());
        assert!(book.weight(&liar.author(), &me.author()) < before);
        book.blocked.insert(liar.author());
        assert_eq!(confidence(&r, &[], &book, &me.author(), 0), 0.0);
    }

    #[test]
    fn explosive_warning_not_hidden_by_votes() {
        let me = Identity::from_secret_bytes([1; 32]);
        let other = Identity::from_secret_bytes([2; 32]);
        let r = Report::sign(
            body(
                &other,
                ReportKind::ExplosiveSuspected,
                LatLon::new(50.0, 30.0),
                0,
            ),
            &other,
        )
        .unwrap();
        let mine = vote(&me, &r, Verdict::Refute, 5);
        let c = confidence(&r, &[&mine], &TrustBook::default(), &me.author(), 10);
        assert!(c >= 0.5);
    }

    #[test]
    fn contacts_count_more_and_rate_limit() {
        let me = Identity::from_secret_bytes([1; 32]);
        let friend = Identity::from_secret_bytes([2; 32]);
        let mut book = TrustBook::default();
        book.contacts.insert(friend.author(), "Петро".into());
        assert!(book.weight(&friend.author(), &me.author()) > 0.7);
        let times: Vec<i64> = (0..6).map(|i| i * 60).collect();
        assert!(!within_rate(&times, 400));
        assert!(within_rate(&times[..5], 400));
    }
}
