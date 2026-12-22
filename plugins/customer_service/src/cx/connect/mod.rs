//! Help desk connections. Each source reads one page per `step`; the driver saves the page and the resume point
//! before asking for the next, so a rate limit or a quit continues where it stopped.
pub mod channeltalk;
pub mod freshdesk;
pub mod zendesk;

use crate::cx::model::{Batch, Connector, Run};
use crate::cx::store::Store;
use crate::cx::util::{fmt, now_local};
use chrono::{Duration, NaiveDateTime};
use serde_json::Value;

pub struct Resp {
    pub status: u16,
    pub retry_after: Option<u64>,
    pub body: String,
}

/// GET only. The real one is `ureq`; tests answer with fixed JSON.
pub trait Http {
    fn get(&self, url: &str, headers: &[(String, String)]) -> Result<Resp, String>;
}

/// Secrets come from the plugin's secret settings and live only in this value.
#[derive(Clone, Default)]
pub struct Creds {
    pub domain: String,
    pub email: String,
    pub key: String,
    pub secret: String,
}

pub enum Step {
    Page {
        batch: Batch,
        cursor: Value,
        done: bool,
    },
    /// The source said to wait this many seconds. Nothing of this page was taken.
    Wait(u64),
    /// Part of a page, then a wait: a 429 in the middle of the page, or the calls one minute may take are spent.
    /// What was read is saved and `cursor` points inside the page.
    Partial {
        batch: Batch,
        cursor: Value,
        wait: u64,
    },
}

/// Per-ticket calls (comments, conversations) one step may make before it pauses for a minute. Zendesk allows
/// 200 a minute on its smallest plan, a Freshdesk trial 50.
pub const ZENDESK_CALLS: usize = 150;
pub const FRESHDESK_CALLS: usize = 40;

/// What is already stored, so a source reads only the conversations that changed.
pub trait Known {
    /// The stored update time of a conversation, by its id in the source.
    fn updated(&self, ext_id: &str) -> Option<String>;
    /// Conversations stored as open that no scan has listed since `at`.
    fn unseen(&self, at: &str, limit: usize) -> Vec<String>;
}

/// Nothing stored yet.
pub struct Nothing;
impl Known for Nothing {
    fn updated(&self, _: &str) -> Option<String> {
        None
    }
    fn unseen(&self, _: &str, _: usize) -> Vec<String> {
        vec![]
    }
}

struct InStore<'a>(&'a Store, &'a str);
impl Known for InStore<'_> {
    fn updated(&self, ext_id: &str) -> Option<String> {
        self.0.updated_at(&format!("{}:{ext_id}", self.1))
    }
    fn unseen(&self, at: &str, limit: usize) -> Vec<String> {
        self.0.unseen_open(self.1, at, limit)
    }
}

pub trait Source {
    /// One page after `cursor` (`Null` the first time: start at `since`).
    fn step(
        &self,
        http: &dyn Http,
        c: &Creds,
        cursor: &Value,
        since: NaiveDateTime,
    ) -> Result<Step, String>;

    /// `step` for a source that compares its list with what is stored.
    fn step_with(
        &self,
        http: &dyn Http,
        c: &Creds,
        cursor: &Value,
        since: NaiveDateTime,
        _known: &dyn Known,
    ) -> Result<Step, String> {
        self.step(http, c, cursor, since)
    }
}

pub fn source(kind: &str) -> Option<Box<dyn Source>> {
    match kind {
        "channeltalk" => Some(Box::new(channeltalk::ChannelTalk)),
        "zendesk" => Some(Box::new(zendesk::Zendesk)),
        "freshdesk" => Some(Box::new(freshdesk::Freshdesk)),
        _ => None,
    }
}

/// Status codes to locale keys. The URL and headers never go into the message.
pub fn check(r: Resp) -> Result<Result<Value, u64>, String> {
    match r.status {
        200..=299 => serde_json::from_str(&r.body)
            .map(Ok)
            .map_err(|_| "error.bad_response".to_string()),
        429 => Ok(Err(r.retry_after.unwrap_or(60).clamp(1, 3600))),
        401 | 403 => Err("error.auth".into()),
        404 => Err("error.not_found_remote".into()),
        _ => Err("error.http".into()),
    }
}

pub struct Real;

impl Http for Real {
    fn get(&self, url: &str, headers: &[(String, String)]) -> Result<Resp, String> {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(30))
            .build();
        let mut req = agent.get(url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let read = |r: ureq::Response| {
            let status = r.status();
            let retry_after = r.header("Retry-After").and_then(|v| v.trim().parse().ok());
            let body = r.into_string().unwrap_or_default();
            Resp {
                status,
                retry_after,
                body,
            }
        };
        match req.call() {
            Ok(r) => Ok(read(r)),
            Err(ureq::Error::Status(_, r)) => Ok(read(r)),
            Err(_) => Err("error.network".into()),
        }
    }
}

/// Pages one run may read before it lets the next tick continue.
pub const PAGES_PER_RUN: usize = 20;

/// Reads pages until the source is done, the page budget is spent, or it says to wait. Each page is saved
/// with its resume point. The run row records new and updated conversations and why it stopped.
pub fn run(
    store: &Store,
    http: &dyn Http,
    creds: &Creds,
    conn: &mut Connector,
    manual: bool,
    pages: usize,
) -> Run {
    let mut run = store.start_run(&conn.kind, manual).unwrap_or_default();
    conn.status = "syncing".into();
    conn.error = None;
    let _ = store.put_connector(conn);
    let Some(src) = source(&conn.kind) else {
        run.status = "failed".into();
        run.error = Some("error.bad_kind".into());
        return finish(store, conn, run);
    };
    let since = now_local() - Duration::days(conn.first_days.clamp(1, 730) as i64);
    let kind = conn.kind.clone();
    let known = InStore(store, &kind);
    // What a page listed besides its changes.
    let mark = |b: &Batch| {
        let at = now_local();
        let _ = store.mark_seen(&kind, &b.seen, &fmt(at));
        let _ = store.end_tickets(&kind, &b.ended, at);
        let _ = store.delete_tickets(&b.deleted);
    };
    for _ in 0..pages.max(1) {
        match src.step_with(http, creds, &conn.cursor, since, &known) {
            Ok(Step::Page {
                batch,
                cursor,
                done,
            }) => {
                let _ = store.upsert_accounts(&batch.accounts);
                match store.upsert(&batch.tickets, now_local()) {
                    Ok(s) => {
                        run.new_rows += s.new;
                        run.updated_rows += s.updated;
                    }
                    Err(e) => {
                        run.status = "failed".into();
                        run.error = Some(if e.starts_with("error.") {
                            e
                        } else {
                            "error.storage".into()
                        });
                        return finish(store, conn, run);
                    }
                }
                mark(&batch);
                conn.cursor = cursor;
                let _ = store.put_connector(conn);
                if done {
                    run.status = "done".into();
                    conn.synced_at = Some(crate::util::now());
                    conn.next_at = None;
                    return finish(store, conn, run);
                }
            }
            Ok(Step::Partial {
                batch,
                cursor,
                wait,
            }) => {
                let _ = store.upsert_accounts(&batch.accounts);
                if let Ok(s) = store.upsert(&batch.tickets, now_local()) {
                    run.new_rows += s.new;
                    run.updated_rows += s.updated;
                }
                mark(&batch);
                conn.cursor = cursor;
                run.status = "rate_wait".into();
                conn.next_at = Some(fmt(now_local() + Duration::seconds(wait as i64)));
                return finish(store, conn, run);
            }
            Ok(Step::Wait(secs)) => {
                run.status = "rate_wait".into();
                conn.next_at = Some(fmt(now_local() + Duration::seconds(secs as i64)));
                return finish(store, conn, run);
            }
            Err(e) => {
                run.status = "failed".into();
                run.error = Some(e);
                return finish(store, conn, run);
            }
        }
    }
    // Budget spent: the next tick goes on from the saved cursor.
    run.status = "done".into();
    conn.next_at = Some(fmt(now_local()));
    finish(store, conn, run)
}

fn finish(store: &Store, conn: &mut Connector, mut run: Run) -> Run {
    run.ended_at = Some(crate::util::now());
    conn.status = match run.status.as_str() {
        "rate_wait" => "rate_wait".into(),
        "failed" => "error".into(),
        _ if conn.next_at.is_some() => "syncing".into(),
        _ => "ok".into(),
    };
    if run.status == "failed" {
        // A refused key does not fix itself in a minute; other failures get a few minutes.
        let mins = if run.error.as_deref() == Some("error.auth") {
            60
        } else {
            5
        };
        conn.next_at = Some(fmt(now_local() + Duration::minutes(mins)));
    }
    conn.error = run.error.clone();
    conn.tickets = store.count_by_source(&conn.kind);
    let _ = store.put_connector(conn);
    let _ = store.end_run(&run);
    run
}

/// Whether a connection is due at `now`: a saved resume time, else its schedule since the last sync.
pub fn due(c: &Connector, now: NaiveDateTime) -> bool {
    if !c.enabled || c.status == "syncing" && c.next_at.is_none() {
        return false;
    }
    if let Some(n) = c.next_at.as_deref().and_then(crate::cx::util::parse) {
        return now >= n;
    }
    let every = match c.schedule.as_str() {
        "5m" => Duration::minutes(5),
        "15m" => Duration::minutes(15),
        "hourly" => Duration::hours(1),
        "daily" => Duration::days(1),
        _ => return false,
    };
    match c.synced_at.as_deref().and_then(crate::cx::util::parse) {
        Some(last) => now - last >= every,
        None => true,
    }
}

// ---------- JSON helpers shared by the sources ----------

pub fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn opt_text(v: &Value) -> Option<String> {
    Some(text(v)).filter(|s| !s.is_empty())
}

/// A time field that may be RFC 3339 text or Unix milliseconds.
pub fn time(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => n.as_i64().and_then(crate::cx::util::from_unix).map(fmt),
        Value::String(s) => crate::cx::util::norm(s),
        _ => None,
    }
}

pub fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}
