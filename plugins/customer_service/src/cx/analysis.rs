//! What the VOC, agent, staffing and overview screens show. Every number here is a `Kpis` value from
//! `metrics.rs` over a `Scope`, or a sum of the same derived columns.
use crate::cx::metrics::*;
use crate::cx::model::Settings;
use crate::cx::util::parse;
use chrono::{Duration, NaiveDate};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Count, angry count, answer rate and average handling of one keyword.
type KeywordCount = (i64, i64, Option<f64>, Option<f64>);
/// Average quality score, checks and criteria versions of one person.
pub type PersonQa = (Option<f64>, i64, i64);

fn e(x: rusqlite::Error) -> String {
    x.to_string()
}

pub fn days_between(from: &str, to: &str) -> i64 {
    match (
        NaiveDate::parse_from_str(from, "%Y-%m-%d"),
        NaiveDate::parse_from_str(to, "%Y-%m-%d"),
    ) {
        (Ok(a), Ok(b)) => (b - a).num_days() + 1,
        _ => 1,
    }
    .max(1)
}

// ---------- LTV loss ----------

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Ltv {
    pub loss: f64,
    pub churned: i64,
    pub aov: Option<f64>,
    pub refunds: f64,
    pub refund_n: i64,
    pub customers: i64,
    /// Customers whose waiting days have not passed yet: neither gone nor kept.
    pub watching: i64,
    pub days: f64,
}

/// LTV loss per value of `col`: customers with earlier orders who have not ordered in the `days` after the
/// conversation (their average order value each), plus orders refunded within 14 days after it. A customer whose
/// `days` have not passed by `now` is counted as watching, not as gone.
pub fn ltv_by(
    conn: &Connection,
    scope: &Scope,
    col: &str,
    days: f64,
    now: &str,
) -> Result<HashMap<String, Ltv>, String> {
    let (w, p) = scope.sql();
    let sql = format!(
        "SELECT coalesce(b.{col}, ''), b.customer_key, b.created_at FROM ({BASE}) b WHERE {w} AND b.inbound = 1 AND b.customer_key <> '' ORDER BY b.created_at"
    );
    let mut st = conn.prepare(&sql).map_err(e)?;
    let rows: Vec<(String, String, String)> = st
        .query_map(rusqlite::params_from_iter(p), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(e)?
        .flatten()
        .collect();
    let mut orders: HashMap<String, Vec<(String, String, f64, bool)>> = HashMap::new();
    {
        let mut st = conn
            .prepare("SELECT customer_key, id, at, amount, refunded FROM cx_orders")
            .map_err(e)?;
        for r in st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, i64>(4)? == 1,
                ))
            })
            .map_err(e)?
            .flatten()
        {
            orders.entry(r.0).or_default().push((r.1, r.2, r.3, r.4));
        }
    }
    let mut first: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut refunds: HashMap<String, BTreeMap<String, f64>> = HashMap::new();
    for (v, cust, at) in &rows {
        first
            .entry((v.clone(), cust.clone()))
            .or_insert_with(|| at.clone());
        let until = parse(at)
            .map(|t| crate::cx::util::fmt(t + Duration::days(14)))
            .unwrap_or_default();
        for (id, oat, amount, refunded) in orders.get(cust).into_iter().flatten() {
            if *refunded && oat.as_str() >= at.as_str() && oat.as_str() <= until.as_str() {
                refunds
                    .entry(v.clone())
                    .or_default()
                    .insert(id.clone(), *amount);
            }
        }
    }
    let mut out: HashMap<String, Ltv> = HashMap::new();
    for ((v, cust), at) in first {
        let o = out.entry(v.clone()).or_default();
        o.customers += 1;
        let list = orders.get(&cust).map(Vec::as_slice).unwrap_or(&[]);
        let before: Vec<f64> = list
            .iter()
            .filter(|x| x.1.as_str() < at.as_str() && !x.3)
            .map(|x| x.2)
            .collect();
        let after = list.iter().any(|x| x.1.as_str() > at.as_str() && !x.3);
        let waited = parse(&at)
            .map(|t| crate::cx::util::fmt(t + Duration::minutes((days * 1440.0) as i64)))
            .is_some_and(|end| end.as_str() <= now);
        if !before.is_empty() && !after && !waited {
            o.watching += 1;
        } else if !before.is_empty() && !after {
            o.churned += 1;
            o.loss += before.iter().sum::<f64>() / before.len() as f64;
        }
    }
    for (v, map) in refunds {
        let o = out.entry(v).or_default();
        o.refunds = map.values().sum();
        o.refund_n = map.len() as i64;
    }
    for o in out.values_mut() {
        o.days = days;
        o.aov = (o.churned > 0).then(|| o.loss / o.churned as f64);
        o.loss += o.refunds;
    }
    Ok(out)
}

// ---------- VOC types ----------

#[derive(Clone, Debug, Default, Serialize)]
pub struct TypeRow {
    pub value: String,
    pub cur: Kpis,
    pub prev: Kpis,
    pub share: f64,
    pub delta: Option<f64>,
    pub ltv: Option<Ltv>,
    pub trend: Vec<i64>,
}

pub fn trend_days(from: &str, to: &str) -> Vec<String> {
    let (Ok(a), Ok(b)) = (
        NaiveDate::parse_from_str(from, "%Y-%m-%d"),
        NaiveDate::parse_from_str(to, "%Y-%m-%d"),
    ) else {
        return vec![];
    };
    let mut out = vec![];
    let mut d = a;
    while d <= b && out.len() < 400 {
        out.push(d.format("%Y-%m-%d").to_string());
        d += Duration::days(1);
    }
    out
}

/// One row per type of `axis`, with the previous period and the sort the screen asked for.
pub fn types(
    conn: &Connection,
    cur: &Scope,
    prev: &Scope,
    axis: &str,
    sort: &str,
    with_ltv: bool,
    s: &crate::cx::model::Settings,
) -> Result<Vec<TypeRow>, String> {
    let now = kpis_by(conn, cur, axis)?;
    let before: HashMap<String, Kpis> = kpis_by(conn, prev, axis)?.into_iter().collect();
    let total: i64 = now
        .iter()
        .filter(|(v, _)| !v.is_empty())
        .map(|(_, k)| k.inbound)
        .sum();
    let ltv = if with_ltv {
        ltv_by(
            conn,
            cur,
            axis,
            s.ltv_days,
            &crate::cx::util::fmt(crate::cx::util::now_local()),
        )?
    } else {
        HashMap::new()
    };
    let days = trend_days(&cur.from, &cur.to);
    let mut daily: HashMap<(String, String), i64> = HashMap::new();
    {
        let (w, p) = cur.sql();
        let sql = format!(
            "SELECT coalesce(b.{axis}, ''), b.day, sum(b.inbound) FROM ({BASE}) b WHERE {w} GROUP BY 1, 2"
        );
        let mut st = conn.prepare(&sql).map_err(e)?;
        for r in st
            .query_map(rusqlite::params_from_iter(p), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(e)?
            .flatten()
        {
            daily.insert((r.0, r.1), r.2);
        }
    }
    let mut rows: Vec<TypeRow> = now
        .into_iter()
        .filter(|(v, k)| !v.is_empty() && k.inbound > 0)
        .map(|(v, k)| {
            let prev = before.get(&v).cloned().unwrap_or_default();
            TypeRow {
                share: if total > 0 {
                    k.inbound as f64 / total as f64 * 100.0
                } else {
                    0.0
                },
                delta: change_pct(k.inbound as f64, prev.inbound as f64),
                ltv: with_ltv.then(|| ltv.get(&v).cloned().unwrap_or_default()),
                trend: days
                    .iter()
                    .map(|d| daily.get(&(v.clone(), d.clone())).copied().unwrap_or(0))
                    .collect(),
                value: v,
                cur: k,
                prev,
            }
        })
        .collect();
    sort_types(&mut rows, sort);
    Ok(rows)
}

pub fn sort_types(rows: &mut [TypeRow], sort: &str) {
    let key = |r: &TypeRow| -> f64 {
        match sort {
            // A type that was absent before is treated as the largest rise.
            "surge" => r.delta.unwrap_or(if r.prev.inbound == 0 {
                f64::MAX
            } else {
                f64::MIN
            }),
            "ltv" => r.ltv.as_ref().map(|l| l.loss).unwrap_or(0.0),
            "handle" => r.cur.handle_total,
            _ => r.cur.inbound as f64,
        }
    };
    rows.sort_by(|a, b| {
        key(b)
            .partial_cmp(&key(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.cur.inbound.cmp(&a.cur.inbound))
            .then(a.value.cmp(&b.value))
    });
}

// ---------- keywords ----------

#[derive(Clone, Debug, Default, Serialize)]
pub struct KeywordRow {
    pub keyword: String,
    pub cur: i64,
    pub prev: i64,
    pub delta: Option<f64>,
    pub angry: i64,
    pub answer_rate: Option<f64>,
    pub handle: Option<f64>,
    pub spike: bool,
    /// A word from the watch list, counted in the customers' own messages.
    pub risk: bool,
}

fn keyword_counts(
    conn: &Connection,
    scope: &Scope,
) -> Result<HashMap<String, KeywordCount>, String> {
    let (w, p) = scope.sql();
    let sql = format!(
        "SELECT j.value, count(*), sum(b.angry), avg(b.answered * 100.0), avg(b.handle_min) FROM ({BASE}) b, json_each(b.keywords) j \
WHERE {w} AND b.inbound = 1 GROUP BY j.value"
    );
    let mut st = conn.prepare(&sql).map_err(e)?;
    let out = st
        .query_map(rusqlite::params_from_iter(p), |r| {
            Ok((
                r.get::<_, String>(0)?,
                (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?),
            ))
        })
        .map_err(e)?
        .flatten()
        .collect();
    Ok(out)
}

/// Conversations of the scope whose customer messages hold each word. A word counts once per conversation.
fn text_counts(
    conn: &Connection,
    scope: &Scope,
    words: &[String],
) -> Result<HashMap<String, KeywordCount>, String> {
    if words.is_empty() {
        return Ok(HashMap::new());
    }
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let (w, p) = scope.sql();
    let sql = format!(
        "SELECT b.id, b.angry, b.answered, b.handle_min, m.text FROM ({BASE}) b JOIN cx_messages m ON m.ticket = b.id \
WHERE {w} AND b.inbound = 1 AND m.sender = 'customer'"
    );
    let mut st = conn.prepare(&sql).map_err(e)?;
    let mut rows = st.query(rusqlite::params_from_iter(p)).map_err(e)?;
    // Per word: ticket id to (angry, answered, handling).
    type Hits = HashMap<String, (i64, i64, Option<f64>)>;
    let mut hits: Vec<Hits> = vec![HashMap::new(); words.len()];
    while let Some(r) = rows.next().map_err(e)? {
        let text = r.get::<_, String>(4).map_err(e)?.to_lowercase();
        for (i, word) in lower.iter().enumerate() {
            if text.contains(word.as_str()) {
                hits[i].insert(
                    r.get(0).map_err(e)?,
                    (
                        r.get(1).map_err(e)?,
                        r.get(2).map_err(e)?,
                        r.get(3).map_err(e)?,
                    ),
                );
            }
        }
    }
    Ok(words
        .iter()
        .zip(hits)
        .filter(|(_, h)| !h.is_empty())
        .map(|(word, h)| {
            let n = h.len() as i64;
            let mins: Vec<f64> = h.values().filter_map(|x| x.2).collect();
            let angry = h.values().map(|x| x.0).sum();
            let answered: i64 = h.values().map(|x| x.1).sum();
            (
                word.clone(),
                (
                    n,
                    angry,
                    Some(answered as f64 * 100.0 / n as f64),
                    (!mins.is_empty()).then(|| mins.iter().sum::<f64>() / mins.len() as f64),
                ),
            )
        })
        .collect())
}

/// Complaint keywords of `a` against `b`, most frequent first. A spike rises at least `spike_pct` and has at
/// least `spike_min` conversations; the change uses the same formula as everywhere else. `risk` words come first and
/// are counted in the customers' messages, so they do not depend on what the model picked.
pub fn keywords(
    conn: &Connection,
    a: &Scope,
    b: &Scope,
    s: &Settings,
    risk: &[String],
    limit: usize,
) -> Result<Vec<KeywordRow>, String> {
    let mut now = keyword_counts(conn, a)?;
    let mut before = keyword_counts(conn, b)?;
    for w in risk {
        now.remove(w);
        before.remove(w);
    }
    now.extend(text_counts(conn, a, risk)?);
    before.extend(text_counts(conn, b, risk)?);
    let mut keys: BTreeSet<String> = now.keys().cloned().collect();
    keys.extend(before.keys().cloned());
    let mut rows: Vec<KeywordRow> = keys
        .into_iter()
        .map(|k| {
            let (cur, angry, ar, h) = now.get(&k).cloned().unwrap_or((0, 0, None, None));
            let prev = before.get(&k).map(|x| x.0).unwrap_or(0);
            let delta = change_pct(cur as f64, prev as f64);
            KeywordRow {
                spike: is_spike(cur, prev, s),
                risk: risk.contains(&k),
                keyword: k,
                cur,
                prev,
                delta,
                angry,
                answer_rate: ar,
                handle: h,
            }
        })
        .collect();
    rows.sort_by(|x, y| {
        y.risk
            .cmp(&x.risk)
            .then(y.cur.cmp(&x.cur))
            .then(y.prev.cmp(&x.prev))
            .then(x.keyword.cmp(&y.keyword))
    });
    rows.truncate(limit);
    Ok(rows)
}

pub fn is_spike(cur: i64, prev: i64, s: &Settings) -> bool {
    if cur < s.spike_min {
        return false;
    }
    match change_pct(cur as f64, prev as f64) {
        Some(d) => d >= s.spike_pct,
        None => prev == 0,
    }
}

// ---------- agents ----------

#[derive(Clone, Debug, Default, Serialize)]
pub struct AgentRow {
    pub person: String,
    pub name: String,
    pub affiliation: String,
    pub vendor: String,
    pub cur: Kpis,
    pub prev: Kpis,
    pub per_day: f64,
    pub qa: Option<f64>,
    pub qa_n: i64,
    pub qa_versions: i64,
    pub occupancy: Option<f64>,
}

pub fn qa_by_person(conn: &Connection, scope: &Scope) -> Result<HashMap<String, PersonQa>, String> {
    let (w, p) = scope.sql();
    let sql = format!(
        "SELECT b.person, avg(q.total), count(q.total), count(DISTINCT q.version) FROM ({BASE}) b JOIN cx_qa q ON q.ticket = b.id \
WHERE {w} AND q.total IS NOT NULL GROUP BY b.person"
    );
    let mut st = conn.prepare(&sql).map_err(e)?;
    let out = st
        .query_map(rusqlite::params_from_iter(p), |r| {
            Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
        })
        .map_err(e)?
        .flatten()
        .collect();
    Ok(out)
}

/// Handling load (after concurrency) of each person.
fn load_by_person(
    conn: &Connection,
    scope: &Scope,
    s: &Settings,
) -> Result<HashMap<String, f64>, String> {
    let (w, p) = scope.sql();
    let sql = format!(
        "SELECT b.person, b.channel, coalesce(sum(CASE WHEN b.inbound = 1 THEN b.handle_min END), 0) FROM ({BASE}) b WHERE {w} GROUP BY 1, 2"
    );
    let mut st = conn.prepare(&sql).map_err(e)?;
    let mut out: HashMap<String, f64> = HashMap::new();
    for (person, channel, mins) in st
        .query_map(rusqlite::params_from_iter(p), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
            ))
        })
        .map_err(e)?
        .flatten()
    {
        *out.entry(person).or_default() += mins / s.concurrency_of(&channel);
    }
    Ok(out)
}

pub fn agents(
    conn: &Connection,
    cur: &Scope,
    prev: &Scope,
    s: &Settings,
    people: &[crate::cx::model::Person],
) -> Result<Vec<AgentRow>, String> {
    let mut cur = cur.clone();
    let mut prev = prev.clone();
    cur.people_only = true;
    prev.people_only = true;
    let now = kpis_by(conn, &cur, "person")?;
    let before: HashMap<String, Kpis> = kpis_by(conn, &prev, "person")?.into_iter().collect();
    let qa = qa_by_person(conn, &cur)?;
    let load = load_by_person(conn, &cur, s)?;
    let days = days_between(&cur.from, &cur.to);
    let one = staffing(0.0, 1, days, s);
    let working_days = (days as f64 * s.days_per_week / 7.0).max(1.0);
    let by_id: HashMap<&str, &crate::cx::model::Person> =
        people.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut rows: Vec<AgentRow> = now
        .into_iter()
        .filter_map(|(id, k)| {
            let p = by_id.get(id.as_str())?;
            let (qa_avg, qa_n, qa_versions) = qa.get(&id).cloned().unwrap_or((None, 0, 0));
            Some(AgentRow {
                name: p.name.clone(),
                affiliation: p.affiliation.clone(),
                vendor: p.vendor.clone(),
                prev: before.get(&id).cloned().unwrap_or_default(),
                per_day: k.closed as f64 / working_days,
                occupancy: (one.per_agent_min > 0.0 && k.handle_missing == 0)
                    .then(|| load.get(&id).copied().unwrap_or(0.0) / one.per_agent_min * 100.0),
                qa: qa_avg,
                qa_n,
                qa_versions,
                person: id,
                cur: k,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        (b.cur.inbound + b.cur.outbound)
            .cmp(&(a.cur.inbound + a.cur.outbound))
            .then(a.name.cmp(&b.name))
    });
    Ok(rows)
}

/// People who answered at least one conversation in the scope.
pub fn active_people(conn: &Connection, scope: &Scope) -> Result<i64, String> {
    let mut sc = scope.clone();
    sc.people_only = true;
    let (w, p) = sc.sql();
    conn.query_row(
        &format!("SELECT count(DISTINCT b.person) FROM ({BASE}) b WHERE {w}"),
        rusqlite::params_from_iter(p),
        |r| r.get(0),
    )
    .map_err(e)
}

pub fn staffing_for(
    conn: &Connection,
    scope: &Scope,
    s: &Settings,
) -> Result<(Staffing, Vec<(String, Kpis)>), String> {
    let by = kpis_by(conn, scope, "channel")?;
    let load = load_minutes(&by, s);
    let agents = if s.headcount > 0 {
        s.headcount
    } else {
        active_people(conn, scope)?
    };
    let first: Option<String> = conn
        .query_row(
            "SELECT min(substr(created_at, 1, 10)) FROM cx_tickets",
            [],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    let today = crate::board::period::ymd(crate::cx::util::now_local().date());
    Ok((
        crate::cx::metrics::staffing_in(
            load,
            agents,
            &scope.from,
            &scope.to,
            first.as_deref(),
            &today,
            s,
        )
        .without(missing_minutes(&by)),
        by,
    ))
}

/// The last week that has ended (Monday to Sunday before this week), for the overview's staffing line.
pub fn last_full_week(today: NaiveDate) -> (String, String) {
    use crate::board::period::ymd;
    use chrono::Datelike;
    let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
    (
        ymd(monday - Duration::days(7)),
        ymd(monday - Duration::days(1)),
    )
}

/// Recent complete-or-current periods for the staffing screen, oldest first.
pub fn staffing_periods(grain: &str, today: NaiveDate) -> Vec<(String, String)> {
    use crate::board::period::{shift_months, ymd};
    use chrono::Datelike;
    let mut out = vec![];
    match grain {
        "month" => {
            let first = today.with_day(1).unwrap_or(today);
            for i in (0..6).rev() {
                let a = shift_months(first, -i);
                let b = (shift_months(a, 1) - Duration::days(1)).min(today);
                out.push((ymd(a), ymd(b)));
            }
        }
        "quarter" => {
            let q0 = (today.month0() / 3) * 3;
            let first = NaiveDate::from_ymd_opt(today.year(), q0 + 1, 1).unwrap_or(today);
            for i in (0..4).rev() {
                let a = shift_months(first, -3 * i);
                let b = (shift_months(a, 3) - Duration::days(1)).min(today);
                out.push((ymd(a), ymd(b)));
            }
        }
        _ => {
            let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
            for i in (0..8).rev() {
                let a = monday - Duration::days(7 * i);
                let b = (a + Duration::days(6)).min(today);
                out.push((ymd(a), ymd(b)));
            }
        }
    }
    out
}

// ---------- conversation lists ----------

pub fn ticket_rows(
    conn: &Connection,
    scope: &Scope,
    sort: &str,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<Value>), String> {
    let (w, p) = scope.sql();
    let order = match sort {
        "oldest" => "b.created_at ASC",
        "handle" => "b.handle_min DESC NULLS LAST, b.created_at DESC",
        "csat" => "b.csat ASC NULLS LAST, b.created_at DESC",
        "qa" => "q.total ASC NULLS LAST, b.created_at DESC",
        _ => "b.created_at DESC",
    };
    let total: i64 = conn
        .query_row(
            &format!("SELECT count(*) FROM ({BASE}) b WHERE {w}"),
            rusqlite::params_from_iter(p.clone()),
            |r| r.get(0),
        )
        .map_err(e)?;
    let sql = format!(
        "SELECT b.id, b.created_at, b.channel, coalesce(pp.name, ''), b.customer_name, b.subject, \
(SELECT a.summary FROM cx_ai a WHERE a.ticket = b.id), b.sent_in, b.angry, q.total, b.handle_min, b.csat, b.q_type, b.status, \
(SELECT m.text FROM cx_messages m WHERE m.ticket = b.id AND m.sender = 'customer' ORDER BY m.seq LIMIT 1) \
FROM ({BASE}) b LEFT JOIN cx_qa q ON q.ticket = b.id LEFT JOIN cx_people pp ON pp.id = b.person WHERE {w} ORDER BY {order} LIMIT ? OFFSET ?"
    );
    let mut p = p;
    p.push(rusqlite::types::Value::Integer(limit));
    p.push(rusqlite::types::Value::Integer(offset));
    let mut st = conn.prepare(&sql).map_err(e)?;
    let rows = st
        .query_map(rusqlite::params_from_iter(p), |r| {
            let summary: Option<String> = r.get(6)?;
            let ask = summary
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|v| v["ask"].as_str().map(String::from))
                .filter(|s| !s.is_empty());
            let subject: String = r.get(5)?;
            let first: Option<String> = r.get(14)?;
            let title = ask
                .or_else(|| Some(subject).filter(|s| !s.is_empty()))
                .or(first)
                .unwrap_or_default();
            Ok(json!({
                "id": r.get::<_, String>(0)?, "at": r.get::<_, String>(1)?, "channel": r.get::<_, String>(2)?,
                "agent": r.get::<_, String>(3)?, "customer": r.get::<_, Option<String>>(4)?,
                "summary": crate::util::clip(&title, 120), "sent_in": r.get::<_, Option<String>>(7)?, "angry": r.get::<_, i64>(8)? == 1,
                "qa": r.get::<_, Option<f64>>(9)?, "handle": r.get::<_, Option<f64>>(10)?, "csat": r.get::<_, Option<f64>>(11)?,
                "q_type": r.get::<_, Option<String>>(12)?, "status": r.get::<_, String>(13)?,
            }))
        })
        .map_err(e)?
        .flatten()
        .collect();
    Ok((total, rows))
}

/// Representative customer sentences of a type: the first customer line of its most recent conversations.
pub fn quotes(conn: &Connection, scope: &Scope, n: i64) -> Result<Vec<String>, String> {
    let (w, mut p) = scope.sql();
    p.push(rusqlite::types::Value::Integer(n));
    let sql = format!(
        "SELECT (SELECT m.text FROM cx_messages m WHERE m.ticket = b.id AND m.sender = 'customer' ORDER BY m.seq LIMIT 1) AS q \
FROM ({BASE}) b WHERE {w} AND b.inbound = 1 AND q IS NOT NULL ORDER BY b.angry DESC, b.created_at DESC LIMIT ?"
    );
    let mut st = conn.prepare(&sql).map_err(e)?;
    let out = st
        .query_map(rusqlite::params_from_iter(p), |r| r.get::<_, String>(0))
        .map_err(e)?
        .flatten()
        .map(|s| crate::util::clip(&s, 140))
        .collect();
    Ok(out)
}
