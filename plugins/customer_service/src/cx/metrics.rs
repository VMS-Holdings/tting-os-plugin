//! The one definition of every CX metric. Each conversation gets its derived values here once; every screen,
//! the data section's inquiry metrics, alerts and reports add up the same columns.
use crate::cx::model::{Settings, Ticket};
use crate::cx::util::{minutes, parse};
use chrono::NaiveDateTime;
use rusqlite::{Connection, types::Value as Sql};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Derived {
    pub inbound: bool,
    pub answered: bool,
    pub frt_min: Option<f64>,
    pub handle_min: Option<f64>,
    pub resolve_min: Option<f64>,
    pub close_eff: Option<String>,
    pub sla_met: Option<bool>,
    pub cost: Option<f64>,
    pub agent_account: String,
}

/// Derived values of one conversation at `now`.
/// - Closed: the source's close time. CSV files have no state, so theirs is the last message once
///   `close_after_hours` have passed since it; a connected help desk's open conversation stays open.
/// - First response: first agent reply minus received. Handling: minutes the source measured, else the minutes per
///   conversation the person entered. The time from first reply to close is not working time and is never used.
/// - Resolution: resolved (else closed) minus received. Cost: labour cost x handling minutes / monthly work minutes.
pub fn derive(t: &Ticket, s: &Settings, now: NaiveDateTime) -> Derived {
    let inbound = t.first_speaker != "agent";
    let stateless = t.source == "csv" || t.source == "phone";
    let close_eff = t.closed_at.clone().or_else(|| {
        if !stateless {
            return None;
        }
        let last = t.last_message_at.as_deref().and_then(parse)?;
        let waited = (now - last).num_seconds() as f64 / 3600.0;
        (waited >= s.close_after_hours).then(|| crate::cx::util::fmt(last))
    });
    let nonneg = |v: Option<f64>| v.filter(|x| x.is_finite() && *x >= 0.0);
    let answered = inbound && t.first_response_at.is_some();
    let frt_min = if inbound {
        nonneg(
            t.first_response_at
                .as_deref()
                .and_then(|f| minutes(&t.created_at, f)),
        )
    } else {
        None
    };
    let resolve_min = nonneg(
        t.resolved_at
            .as_deref()
            .or(close_eff.as_deref())
            .and_then(|r| minutes(&t.created_at, r)),
    );
    let sla_met = if !inbound {
        None
    } else if let (Some(f), Some(limit)) = (frt_min, s.sla_of(&t.channel)) {
        Some(f <= limit + 1e-9)
    } else if close_eff.is_some() && !answered {
        Some(false)
    } else {
        None
    };
    let agent_account = if s.agent_basis == "start" {
        first_nonempty(&t.start_agent, &t.end_agent)
    } else {
        first_nonempty(&t.end_agent, &t.start_agent)
    };
    let handle_min = nonneg(t.work_min).or_else(|| {
        (answered || !inbound)
            .then(|| s.handle_of(&t.channel, &agent_account))
            .flatten()
    });
    let cost = handle_min.map(|h| s.labor_cost * h / s.work_minutes);
    Derived {
        inbound,
        answered,
        frt_min,
        handle_min,
        resolve_min,
        close_eff,
        sla_met,
        cost,
        agent_account,
    }
}

fn first_nonempty(a: &str, b: &str) -> String {
    if a.is_empty() { b } else { a }.to_string()
}

/// Which conversations a number covers. Dates are received dates, inclusive.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub from: String,
    pub to: String,
    pub channel: Option<String>,
    pub person: Option<String>,
    pub affiliation: Option<String>,
    pub angry_only: bool,
    /// `(axis, value)` pairs, all of them must match.
    pub types: Vec<(String, String)>,
    pub product: Option<String>,
    pub keyword: Option<String>,
    /// `keyword` is looked up in what the customer wrote, not in the model's keywords.
    pub in_text: bool,
    /// Only conversations a person (not a bot or an excluded account) answered.
    pub people_only: bool,
    /// Only conversations the customer started, as the VOC counts are.
    pub inbound_only: bool,
}

/// Every column a CX query needs, one row per conversation.
pub const BASE: &str = "SELECT t.*, substr(t.created_at, 1, 10) AS day, coalesce(a.angry, 0) AS angry, a.q_type AS q_type, \
a.service_type AS service_type, a.customer_type AS customer_type, a.sent_in AS sent_in, a.sent_out AS sent_out, \
a.keywords AS keywords, coalesce(acc.person, '') AS person, coalesce(p.affiliation, '') AS affiliation, \
coalesce(acc.kind, '') AS acc_kind, CASE WHEN coalesce(acc.excluded, 0) = 1 OR coalesce(p.excluded, 0) = 1 OR acc.kind IN ('bot', 'system') THEN 1 ELSE 0 END AS excluded \
FROM cx_tickets t LEFT JOIN cx_ai a ON a.ticket = t.id LEFT JOIN cx_accounts acc ON acc.id = t.agent_account \
LEFT JOIN cx_people p ON p.id = acc.person";

impl Scope {
    pub fn period(from: &str, to: &str) -> Self {
        Scope {
            from: from.into(),
            to: to.into(),
            ..Default::default()
        }
    }

    /// `WHERE` over the `BASE` columns (as `b`) and its parameters.
    pub fn sql(&self) -> (String, Vec<Sql>) {
        let mut w = vec!["b.day >= ?".to_string(), "b.day <= ?".to_string()];
        let mut p: Vec<Sql> = vec![Sql::Text(self.from.clone()), Sql::Text(self.to.clone())];
        if let Some(c) = &self.channel {
            w.push("b.channel = ?".into());
            p.push(Sql::Text(c.clone()));
        }
        if let Some(x) = &self.person {
            w.push("b.person = ?".into());
            p.push(Sql::Text(x.clone()));
        }
        if let Some(x) = &self.affiliation {
            w.push("b.affiliation = ?".into());
            p.push(Sql::Text(x.clone()));
        }
        if self.angry_only {
            w.push("b.angry = 1".into());
        }
        for (axis, v) in &self.types {
            if crate::cx::model::AXES.contains(&axis.as_str()) {
                w.push(format!("b.{axis} = ?"));
                p.push(Sql::Text(v.clone()));
            }
        }
        if let Some(x) = &self.product {
            w.push("b.product = ?".into());
            p.push(Sql::Text(x.clone()));
        }
        if self.people_only {
            w.push("b.excluded = 0 AND b.person <> ''".into());
        }
        if self.inbound_only {
            w.push("b.inbound = 1".into());
        }
        if let Some(k) = &self.keyword {
            w.push(if self.in_text {
                "EXISTS (SELECT 1 FROM cx_messages m WHERE m.ticket = b.id AND m.sender = 'customer' AND instr(lower(m.text), lower(?)) > 0)".into()
            } else {
                "EXISTS (SELECT 1 FROM json_each(b.keywords) j WHERE j.value = ?)".into()
            });
            p.push(Sql::Text(k.clone()));
        }
        (w.join(" AND "), p)
    }
}

/// The base metrics over one scope. Rates are percents. All averages are over inbound conversations.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Kpis {
    pub inbound: i64,
    pub outbound: i64,
    pub answer_rate: Option<f64>,
    pub frt: Option<f64>,
    pub handle: Option<f64>,
    pub resolve: Option<f64>,
    pub cost: Option<f64>,
    pub csat: Option<f64>,
    pub csat_n: i64,
    pub angry: i64,
    pub angry_rate: Option<f64>,
    pub recontact_rate: Option<f64>,
    pub sla_rate: Option<f64>,
    pub handle_total: f64,
    pub cost_total: f64,
    pub closed: i64,
    /// Answered conversations with neither measured nor entered working minutes.
    pub handle_missing: i64,
}

/// The aggregate columns, in `Kpis` order. Kept next to the data-section metric definitions in `template.rs`.
pub const AGG: &str = "coalesce(sum(b.inbound), 0), coalesce(sum(1 - b.inbound), 0), \
avg(CASE WHEN b.inbound = 1 THEN b.answered * 100.0 END), \
avg(CASE WHEN b.inbound = 1 AND b.answered = 1 THEN b.frt_min END), \
avg(CASE WHEN b.inbound = 1 THEN b.handle_min END), \
avg(CASE WHEN b.inbound = 1 THEN b.resolve_min END), \
avg(CASE WHEN b.inbound = 1 THEN b.cost END), \
avg(CASE WHEN b.inbound = 1 THEN b.csat END), count(CASE WHEN b.inbound = 1 THEN b.csat END), \
coalesce(sum(b.inbound * b.angry), 0), avg(CASE WHEN b.inbound = 1 THEN b.angry * 100.0 END), \
avg(CASE WHEN b.inbound = 1 THEN b.recontact * 100.0 END), \
avg(CASE WHEN b.inbound = 1 THEN b.sla_met * 100.0 END), \
coalesce(sum(CASE WHEN b.inbound = 1 THEN b.handle_min END), 0), coalesce(sum(CASE WHEN b.inbound = 1 THEN b.cost END), 0), \
count(b.close_eff), \
coalesce(sum(CASE WHEN b.inbound = 1 AND b.answered = 1 AND b.handle_min IS NULL THEN 1 ELSE 0 END), 0)";

pub fn read_kpis(r: &rusqlite::Row, at: usize) -> rusqlite::Result<Kpis> {
    Ok(Kpis {
        inbound: r.get(at)?,
        outbound: r.get(at + 1)?,
        answer_rate: r.get(at + 2)?,
        frt: r.get(at + 3)?,
        handle: r.get(at + 4)?,
        resolve: r.get(at + 5)?,
        cost: r.get(at + 6)?,
        csat: r.get(at + 7)?,
        csat_n: r.get(at + 8)?,
        angry: r.get(at + 9)?,
        angry_rate: r.get(at + 10)?,
        recontact_rate: r.get(at + 11)?,
        sla_rate: r.get(at + 12)?,
        handle_total: r.get(at + 13)?,
        cost_total: r.get(at + 14)?,
        closed: r.get(at + 15)?,
        handle_missing: r.get(at + 16)?,
    })
}

pub fn kpis(conn: &Connection, scope: &Scope) -> Result<Kpis, String> {
    let (w, p) = scope.sql();
    let sql = format!("SELECT {AGG} FROM ({BASE}) b WHERE {w}");
    conn.query_row(&sql, rusqlite::params_from_iter(p), |r| read_kpis(r, 0))
        .map_err(|e| e.to_string())
}

/// The same metrics for each value of a column (`channel`, `person`, an axis, `day`...).
pub fn kpis_by(conn: &Connection, scope: &Scope, col: &str) -> Result<Vec<(String, Kpis)>, String> {
    let ok = [
        "channel",
        "person",
        "day",
        "q_type",
        "service_type",
        "customer_type",
        "product",
        "affiliation",
    ];
    if !ok.contains(&col) {
        return Err("bad column".into());
    }
    let (w, p) = scope.sql();
    let sql = format!(
        "SELECT coalesce(b.{col}, ''), {AGG} FROM ({BASE}) b WHERE {w} GROUP BY coalesce(b.{col}, '')"
    );
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = st
        .query_map(rusqlite::params_from_iter(p), |r| {
            Ok((r.get::<_, String>(0)?, read_kpis(r, 1)?))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Handling minutes counted for staffing: each channel's handling minutes divided by how many conversations
/// one agent handles there at once.
pub fn load_minutes(by_channel: &[(String, Kpis)], s: &Settings) -> f64 {
    by_channel
        .iter()
        .map(|(c, k)| k.handle_total / s.concurrency_of(c))
        .sum()
}

/// Signed change in percent, one formula for every screen: (current - previous) / previous x 100.
pub fn change_pct(cur: f64, prev: f64) -> Option<f64> {
    (prev != 0.0 && cur.is_finite() && prev.is_finite()).then(|| (cur - prev) / prev.abs() * 100.0)
}

pub fn opt_change(cur: Option<f64>, prev: Option<f64>) -> Option<f64> {
    change_pct(cur?, prev?)
}

/// Occupancy bands from the staffing table (CX team size guide): lower bound in percent and key.
pub const BANDS: [(f64, &str, &str); 10] = [
    (100.0, "over", "danger"),
    (95.0, "hire", "danger"),
    (90.0, "stress", "warn"),
    (85.0, "fatigue", "warn"),
    (80.0, "best", "ok"),
    (70.0, "training", ""),
    (60.0, "some_room", ""),
    (50.0, "room", ""),
    (40.0, "consider_cut", "warn"),
    (f64::NEG_INFINITY, "cut", "warn"),
];

pub fn band(pct: f64) -> (&'static str, &'static str) {
    BANDS
        .iter()
        .find(|(lo, _, _)| pct >= *lo)
        .map(|(_, k, tone)| (*k, *tone))
        .unwrap_or(("cut", "warn"))
}

/// Target occupancy used for the needed headcount: the top of the best band.
pub const TARGET_OCCUPANCY: f64 = 0.85;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Staffing {
    /// Handling minutes after concurrency.
    pub load_min: f64,
    /// Minutes one agent can spend with customers over the period.
    pub per_agent_min: f64,
    pub agents: i64,
    pub available_min: f64,
    pub occupancy: Option<f64>,
    pub band: String,
    pub tone: String,
    pub needed: Option<i64>,
    pub gap: Option<i64>,
    pub days: i64,
    /// `in_progress` (the period has not ended) or `partial` (data starts inside it): no band, needed or gap.
    pub partial: String,
    /// Channels with answered conversations and no working minutes: nothing is worked out until they are filled in.
    pub needs_input: Vec<String>,
}

/// Occupancy = total handling time / total available time (CX team size guide).
/// Available time = agents x hours per day x working days x (1 - shrinkage). Needed = ceil(load / (per agent x 0.85)).
pub fn staffing(load_min: f64, agents: i64, days: i64, s: &Settings) -> Staffing {
    let working_days = days as f64 * s.days_per_week / 7.0;
    let per_agent_min = s.hours_per_day * 60.0 * working_days * (1.0 - s.shrinkage_pct / 100.0);
    let available_min = per_agent_min * agents as f64;
    let occupancy = (available_min > 0.0).then(|| load_min / available_min * 100.0);
    // The band reads the same rounded percent the screen shows.
    let (band, tone) = occupancy.map(|o| band(o.round())).unwrap_or(("", ""));
    let needed = (per_agent_min > 0.0)
        .then(|| (load_min / (per_agent_min * TARGET_OCCUPANCY)).ceil() as i64);
    Staffing {
        load_min,
        per_agent_min,
        agents,
        available_min,
        occupancy,
        band: band.into(),
        tone: tone.into(),
        needed,
        gap: needed.map(|n| n - agents),
        days,
        partial: String::new(),
        needs_input: vec![],
    }
}

/// `staffing` over the days of the period that have data. A period that has not ended, or that starts before the
/// data does, gets its occupancy with no band, needed headcount or gap.
pub fn staffing_in(
    load_min: f64,
    agents: i64,
    from: &str,
    to: &str,
    first_day: Option<&str>,
    today: &str,
    s: &Settings,
) -> Staffing {
    let start = first_day.filter(|f| *f > from).unwrap_or(from);
    let end = if to > today { today } else { to };
    let days = crate::cx::analysis::days_between(start, end).max(1);
    let mut st = staffing(load_min, agents, days, s);
    st.partial = if to >= today {
        "in_progress".into()
    } else if start != from {
        "partial".into()
    } else {
        String::new()
    };
    if !st.partial.is_empty() {
        st.band.clear();
        st.tone.clear();
        st.needed = None;
        st.gap = None;
    }
    st
}

impl Staffing {
    /// Without working minutes for some channels there is no load to show: no occupancy, band, needed or gap.
    pub fn without(mut self, channels: Vec<String>) -> Self {
        if !channels.is_empty() {
            self.occupancy = None;
            self.band.clear();
            self.tone.clear();
            self.needed = None;
            self.gap = None;
            self.needs_input = channels;
        }
        self
    }
}

/// Channels whose answered conversations have no working minutes.
pub fn missing_minutes(rows: &[(String, Kpis)]) -> Vec<String> {
    rows.iter()
        .filter(|(_, k)| k.handle_missing > 0)
        .map(|(c, _)| c.clone())
        .collect()
}

/// Totals of a list of rows keyed by channel, for the channel share table.
pub fn shares(rows: &[(String, Kpis)]) -> BTreeMap<String, f64> {
    let total: i64 = rows.iter().map(|(_, k)| k.inbound).sum();
    rows.iter()
        .map(|(c, k)| {
            (
                c.clone(),
                if total > 0 {
                    k.inbound as f64 / total as f64 * 100.0
                } else {
                    0.0
                },
            )
        })
        .collect()
}
