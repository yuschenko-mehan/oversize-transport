//! Приватність в умовах війни.
//!
//! Що робимо, щоб позначки не видали колону:
//! * за замовчуванням позначка лише на своєму пристрої (`Visibility::Private`);
//! * публічно — тільки якщо користувач один раз явно дав згоду (`public_consent`) **і** обрав «усім» для позначки;
//! * перед поширенням місце прив'язується до центру клітинки сітки (500 м для аварій і перешкод, 100 м для мостів
//!   і дротів). Саме сітка, а не випадковий зсув: кілька позначок з одного місця не «усереднюються» до точки;
//! * час округлюється (15 хв), а відправлення затримується (15 хв для подій, 3 год для споруд) плюс випадковий
//!   запас до половини затримки, щоб момент появи позначки не збігався з моментом проїзду;
//! * у зонах, які користувач позначив «не публікувати» (наприклад, прифронтові громади), позначки лишаються приватними;
//! * обмеження кількості публічних позначок на добу: багато позначок одного ключа вздовж дороги — це вже трек;
//! * маршрут, трек, швидкість, напрямок і склад колони не передаються взагалі — у форматі для них немає полів.

use crate::identity::Identity;
use crate::kinds::{Measure, ReportKind};
use crate::report::{
    to_e6, Comment, CommentBody, Report, ReportBody, Verdict, Visibility, Vote, VoteBody,
    PROTOCOL_VERSION,
};
use ot_core::geo::point_in_ring;
use ot_core::{Error, LatLon, LocalFrame, Result};
use serde::{Deserialize, Serialize};

const M_PER_DEG: f64 = 111_194.93;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharingPolicy {
    /// Видимість нової позначки, якщо не вказано інше.
    pub default_visibility: Visibility,
    /// Явна згода показувати позначки й профіль рації всім користувачам.
    pub public_consent: bool,
    /// Розмір клітинки загрублення для подій (аварія, перешкода, закрита дорога), м.
    pub dynamic_cell_m: u32,
    /// Розмір клітинки для незмінних споруд (міст, дроти, вузький проїзд), м.
    pub static_cell_m: u32,
    /// Затримка поширення подій, с.
    pub dynamic_delay_s: i64,
    /// Затримка поширення позначок про споруди, с.
    pub static_delay_s: i64,
    /// Додавати випадковий запас до затримки (до половини її).
    pub jitter: bool,
    /// Округлення часу в поширюваних позначках, с.
    pub time_round_s: i64,
    /// Найбільше публічних позначок і голосів від цього пристрою за добу.
    pub max_public_per_day: u32,
    /// Зони, де нічого не публікувати (кільця полігонів).
    pub no_publish_zones: Vec<Vec<LatLon>>,
}

impl Default for SharingPolicy {
    fn default() -> Self {
        Self {
            default_visibility: Visibility::Private,
            public_consent: false,
            dynamic_cell_m: 500,
            static_cell_m: 100,
            dynamic_delay_s: 15 * 60,
            static_delay_s: 3 * 3600,
            jitter: true,
            time_round_s: 15 * 60,
            max_public_per_day: 10,
            no_publish_zones: Vec::new(),
        }
    }
}

/// Прив'язка до центру клітинки сітки зі стороною `cell_m`. Повертає центр і радіус невизначеності.
pub fn snap_to_grid(p: LatLon, cell_m: u32) -> (LatLon, u32) {
    if cell_m == 0 {
        return (p, 0);
    }
    let c = cell_m as f64;
    let dlat = c / M_PER_DEG;
    let lat = ((p.lat / dlat).floor() + 0.5) * dlat;
    let dlon = c / (M_PER_DEG * lat.to_radians().cos().max(0.01));
    let lon = ((p.lon / dlon).floor() + 0.5) * dlon;
    (
        LatLon::new(lat, lon),
        (c * std::f64::consts::FRAC_1_SQRT_2).ceil() as u32,
    )
}

impl SharingPolicy {
    pub fn cell_m(&self, kind: ReportKind) -> u32 {
        if kind.is_static() {
            self.static_cell_m
        } else {
            self.dynamic_cell_m
        }
    }

    pub fn delay_s(&self, kind: Option<ReportKind>) -> i64 {
        match kind {
            Some(k) if k.is_static() => self.static_delay_s,
            _ => self.dynamic_delay_s,
        }
    }

    pub fn in_no_publish_zone(&self, p: LatLon) -> bool {
        self.no_publish_zones.iter().any(|ring| {
            if ring.len() < 3 {
                return false;
            }
            let f = LocalFrame::new(ring[0]);
            let pts: Vec<(f64, f64)> = ring.iter().map(|q| f.to_xy(q)).collect();
            point_in_ring(f.to_xy(&p), &pts)
        })
    }

    /// Яку видимість справді можна дати. Повертає видимість і пояснення, якщо її знижено.
    pub fn effective_visibility(
        &self,
        requested: Visibility,
        at: Option<LatLon>,
    ) -> (Visibility, Option<String>) {
        let mut v = requested;
        let mut why = None;
        if v == Visibility::Public && !self.public_consent {
            v = Visibility::Group;
            why = Some(
                "публічно лише після явної згоди (`oversize community policy --public-consent true`); поширюю лише своїй групі"
                    .to_string(),
            );
        }
        if v > Visibility::Private {
            if let Some(p) = at {
                if self.in_no_publish_zone(p) {
                    v = Visibility::Private;
                    why = Some(
                        "місце в зоні «не публікувати» — позначка лишається на цьому пристрої"
                            .into(),
                    );
                }
            }
        }
        (v, why)
    }

    pub fn round_time(&self, t: i64) -> i64 {
        if self.time_round_s <= 0 {
            t
        } else {
            t - t.rem_euclid(self.time_round_s)
        }
    }

    /// Коли можна відправити (секунди Unix). `rand` — випадкове число для запасу.
    pub fn publish_after(&self, kind: Option<ReportKind>, now: i64, rand: u64) -> i64 {
        let d = self.delay_s(kind).max(0);
        let extra = if self.jitter && d > 1 {
            (rand % (d as u64 / 2 + 1)) as i64
        } else {
            0
        };
        now + d + extra
    }
}

/// Що водій хоче позначити.
#[derive(Clone, Debug)]
pub struct Draft {
    pub kind: ReportKind,
    pub at: LatLon,
    /// Точність власного положення, м (з навігації).
    pub accuracy_m: u32,
    pub measures: Vec<Measure>,
    pub note: Option<String>,
    pub ttl_s: Option<i64>,
    pub visibility: Option<Visibility>,
}

/// Підписана позначка, коли її можна відправити, і чому видимість знижено (якщо так).
pub struct Composed {
    pub report: Report,
    pub publish_after: i64,
    pub notice: Option<String>,
}

/// Складає й підписує позначку з урахуванням налаштувань приватності.
pub fn compose_report(
    d: &Draft,
    who: &Identity,
    policy: &SharingPolicy,
    now: i64,
    rand: u64,
) -> Result<Composed> {
    let requested = d.visibility.unwrap_or(policy.default_visibility);
    let (mut vis, mut notice) = policy.effective_visibility(requested, Some(d.at));
    if vis > d.kind.max_visibility() {
        vis = d.kind.max_visibility();
        notice = Some(format!(
            "«{}» показує, які дороги захищені, тому поширюється лише своїй групі",
            d.kind.label_uk()
        ));
    }
    let ttl = d.ttl_s.unwrap_or_else(|| d.kind.default_ttl_s());
    if ttl <= 0 || ttl > d.kind.max_ttl_s() {
        return Err(Error::invalid(format!(
            "термін дії для «{}» — до {} год",
            d.kind.label_uk(),
            d.kind.max_ttl_s() / 3600
        )));
    }
    let (at, precision, created) = if vis == Visibility::Private {
        (d.at, d.accuracy_m, now)
    } else {
        let (c, r) = snap_to_grid(d.at, policy.cell_m(d.kind));
        (c, r + d.accuracy_m, policy.round_time(now))
    };
    let (lat_e6, lon_e6) = to_e6(at);
    let body = ReportBody {
        v: PROTOCOL_VERSION,
        kind: d.kind,
        lat_e6,
        lon_e6,
        precision_m: precision,
        created_at: created,
        expires_at: created + ttl,
        measures: d.measures.clone(),
        note: d.note.clone().filter(|n| !n.trim().is_empty()),
        visibility: vis,
        author: who.author(),
    };
    let report = Report::sign(body, who)?;
    report.check(now)?;
    let publish_after = if vis == Visibility::Private {
        i64::MAX
    } else {
        policy.publish_after(Some(d.kind), now, rand)
    };
    Ok(Composed {
        report,
        publish_after,
        notice,
    })
}

/// Голос щодо позначки. Видимість не ширша за видимість самої позначки.
pub fn compose_vote(
    report: &Report,
    verdict: Verdict,
    who: &Identity,
    policy: &SharingPolicy,
    requested: Option<Visibility>,
    now: i64,
    rand: u64,
) -> Result<(Vote, i64, Option<String>)> {
    let req = requested
        .unwrap_or(policy.default_visibility)
        .min(report.body.visibility);
    let (vis, notice) = policy.effective_visibility(req, Some(report.body.location()));
    let at = if vis == Visibility::Private {
        now
    } else {
        policy.round_time(now)
    };
    let vote = Vote::sign(
        VoteBody {
            v: PROTOCOL_VERSION,
            report_id: report.id.clone(),
            verdict,
            at,
            expires_at: report.body.expires_at.max(at + 1),
            visibility: vis,
            author: who.author(),
        },
        who,
    )?;
    let after = if vis == Visibility::Private {
        i64::MAX
    } else {
        policy.publish_after(Some(report.body.kind), now, rand)
    };
    Ok((vote, after, notice))
}

/// Коментар в обговоренні позначки. Видимість не ширша за позначку, затримка як у голосу.
pub fn compose_comment(
    report: &Report,
    text: &str,
    who: &Identity,
    policy: &SharingPolicy,
    requested: Option<Visibility>,
    now: i64,
    rand: u64,
) -> Result<(Comment, i64, Option<String>)> {
    let req = requested
        .unwrap_or(policy.default_visibility)
        .min(report.body.visibility);
    let (vis, notice) = policy.effective_visibility(req, Some(report.body.location()));
    let at = if vis == Visibility::Private {
        now
    } else {
        policy.round_time(now)
    };
    let c = Comment::sign(
        CommentBody {
            v: PROTOCOL_VERSION,
            report_id: report.id.clone(),
            text: text.trim().to_string(),
            at,
            expires_at: report.body.expires_at.max(at + 1),
            visibility: vis,
            author: who.author(),
        },
        who,
    )?;
    c.check(now)?;
    let after = if vis == Visibility::Private {
        i64::MAX
    } else {
        policy.publish_after(Some(report.body.kind), now, rand)
    };
    Ok((c, after, notice))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(kind: ReportKind, vis: Visibility) -> Draft {
        Draft {
            kind,
            at: LatLon::new(50.450_123, 30.523_456),
            accuracy_m: 10,
            measures: vec![],
            note: None,
            ttl_s: None,
            visibility: Some(vis),
        }
    }

    #[test]
    fn grid_snapping_is_stable_and_bounded() {
        let p = LatLon::new(50.450_123, 30.523_456);
        let (c, r) = snap_to_grid(p, 500);
        assert!(p.haversine_m(&c) <= r as f64 + 1.0);
        // сусідня точка в тій самій клітинці дає той самий центр — повтор не уточнює місце
        let (c2, _) = snap_to_grid(LatLon::new(50.450_2, 30.523_5), 500);
        assert_eq!(c, c2);
    }

    #[test]
    fn private_by_default_and_public_needs_consent() {
        let me = Identity::from_secret_bytes([9; 32]);
        let pol = SharingPolicy::default();
        let mut d = draft(ReportKind::Accident, Visibility::Public);
        d.visibility = None;
        let c = compose_report(&d, &me, &pol, 1_000_000, 5).unwrap();
        assert_eq!(c.report.body.visibility, Visibility::Private);
        assert_eq!(c.publish_after, i64::MAX);

        let c = compose_report(
            &draft(ReportKind::Accident, Visibility::Public),
            &me,
            &pol,
            1_000_000,
            5,
        )
        .unwrap();
        assert_eq!(c.report.body.visibility, Visibility::Group);
        assert!(c.notice.is_some());

        let pol = SharingPolicy {
            public_consent: true,
            ..SharingPolicy::default()
        };
        let c = compose_report(
            &draft(ReportKind::Accident, Visibility::Public),
            &me,
            &pol,
            1_000_000,
            5,
        )
        .unwrap();
        assert_eq!(c.report.body.visibility, Visibility::Public);
    }

    #[test]
    fn shared_reports_are_coarsened_and_delayed() {
        let me = Identity::from_secret_bytes([9; 32]);
        let pol = SharingPolicy::default();
        let now = 1_700_000_123;
        let d = draft(ReportKind::Accident, Visibility::Group);
        let c = compose_report(&d, &me, &pol, now, 999).unwrap();
        let b = &c.report.body;
        assert!(b.precision_m >= 350, "загрублено: {}", b.precision_m);
        assert_eq!(b.created_at % 900, 0);
        assert!(c.publish_after >= now + 900 && c.publish_after <= now + 900 + 451);
        assert!(d.at.haversine_m(&b.location()) > 0.5);

        // міст — дрібніша клітинка, але довша затримка
        let c = compose_report(
            &draft(ReportKind::LowClearance, Visibility::Group),
            &me,
            &pol,
            now,
            0,
        )
        .unwrap();
        assert!(c.report.body.precision_m < 100);
        assert!(c.publish_after >= now + 3 * 3600);
    }

    #[test]
    fn no_publish_zone_keeps_private() {
        let me = Identity::from_secret_bytes([9; 32]);
        let pol = SharingPolicy {
            public_consent: true,
            no_publish_zones: vec![vec![
                LatLon::new(50.40, 30.40),
                LatLon::new(50.40, 30.60),
                LatLon::new(50.50, 30.60),
                LatLon::new(50.50, 30.40),
            ]],
            ..SharingPolicy::default()
        };
        let c = compose_report(
            &draft(ReportKind::Accident, Visibility::Public),
            &me,
            &pol,
            1_000_000,
            0,
        )
        .unwrap();
        assert_eq!(c.report.body.visibility, Visibility::Private);
        assert!(c.notice.unwrap().contains("не публікувати"));
    }

    #[test]
    fn overhead_net_never_public() {
        let me = Identity::from_secret_bytes([9; 32]);
        let pol = SharingPolicy {
            public_consent: true,
            ..SharingPolicy::default()
        };
        let mut d = draft(ReportKind::OverheadNet, Visibility::Public);
        d.measures = vec![Measure::HeightCm(420), Measure::WidthCm(700)];
        let c = compose_report(&d, &me, &pol, 1_000_000, 0).unwrap();
        assert_eq!(c.report.body.visibility, Visibility::Group);
        assert!(c.notice.is_some());
        assert_eq!(
            c.report.body.measure("width_cm"),
            Some(&Measure::WidthCm(700))
        );
    }

    #[test]
    fn ttl_limited_by_kind() {
        let me = Identity::from_secret_bytes([9; 32]);
        let mut d = draft(ReportKind::Accident, Visibility::Private);
        d.ttl_s = Some(10 * 86_400);
        assert!(compose_report(&d, &me, &SharingPolicy::default(), 1_000_000, 0).is_err());
    }

    #[test]
    fn vote_not_wider_than_report() {
        let me = Identity::from_secret_bytes([9; 32]);
        let pol = SharingPolicy {
            public_consent: true,
            ..SharingPolicy::default()
        };
        let r = compose_report(
            &draft(ReportKind::Accident, Visibility::Group),
            &me,
            &pol,
            1_000_000,
            0,
        )
        .unwrap()
        .report;
        let (v, after, _) = compose_vote(
            &r,
            Verdict::Confirm,
            &me,
            &pol,
            Some(Visibility::Public),
            1_000_100,
            0,
        )
        .unwrap();
        assert_eq!(v.body.visibility, Visibility::Group);
        assert!(after >= 1_000_100 + 900);
    }
}
