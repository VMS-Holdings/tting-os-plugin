//! Conversations that become the user's own tasks in the app.
//!
//! A rule picks conversations (my account, no agent, type, channel, angry, minutes without a reply, tag) and sets
//! the task's priority, due date and project. One pass looks at recent conversations and the linked ones:
//! a new match is made with `app.capture`, a change is sent with `app.update` (only the fields that changed, so
//! what the user edited in the app stays), a closed conversation moves its task to `done` with `app.move` and a
//! reopened one back to `todo`. `app.finish` is a person-only action, so it is never used here.
use crate::cx::util::{fmt, parse};
use chrono::{Duration, NaiveDateTime};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const PRIORITIES: [&str; 5] = ["urgent", "high", "medium", "low", "none"];
pub const ANGRY: [&str; 3] = ["any", "yes", "no"];
/// Conversations started this long ago are looked at; older ones only when they already have a task.
pub const LOOKBACK_HOURS: i64 = 72;
/// New tasks per pass, so a first pass over a large history does not flood the app.
pub const MAX_NEW: usize = 40;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TaskRule {
    pub id: String,
    /// Empty: the default rule's name from the texts (`task.default_<id>`).
    pub name: String,
    pub enabled: bool,
    /// Conversations whose agent account belongs to me.
    pub mine: bool,
    /// Conversations no person answers yet.
    pub unassigned: bool,
    pub types: Vec<String>,
    pub channels: Vec<String>,
    /// `any`, `yes` or `no`.
    pub angry: String,
    /// Minutes since the customer's last message without a reply. 0: any.
    pub wait_min: f64,
    pub tags: Vec<String>,
    /// `urgent`, `high`, `medium`, `low`, `none`.
    pub priority: String,
    /// Due this many hours after the conversation started. 0: no due date.
    pub due_hours: f64,
    /// App project for the task. Empty: the workspace.
    pub project: String,
}

impl Default for TaskRule {
    fn default() -> Self {
        TaskRule {
            id: String::new(),
            name: String::new(),
            enabled: true,
            mine: false,
            unassigned: false,
            types: vec![],
            channels: vec![],
            angry: "any".into(),
            wait_min: 0.0,
            tags: vec![],
            priority: "medium".into(),
            due_hours: 0.0,
            project: String::new(),
        }
    }
}

impl TaskRule {
    pub fn clean(&mut self) {
        if !PRIORITIES.contains(&self.priority.as_str()) {
            self.priority = "medium".into();
        }
        if !ANGRY.contains(&self.angry.as_str()) {
            self.angry = "any".into();
        }
        self.wait_min = self.wait_min.max(0.0);
        self.due_hours = self.due_hours.clamp(0.0, 24.0 * 60.0);
        self.name = crate::util::clip(self.name.trim(), 80);
        self.project = crate::util::clip(self.project.trim(), 200);
        for list in [&mut self.types, &mut self.channels, &mut self.tags] {
            list.retain(|x| !x.trim().is_empty());
            list.dedup();
        }
    }

    pub fn matches(&self, f: &Facts) -> bool {
        if !self.enabled || f.closed {
            return false;
        }
        let who = match (self.mine, self.unassigned) {
            (true, true) => f.mine || !f.assigned,
            (true, false) => f.mine,
            (false, true) => !f.assigned,
            (false, false) => true,
        };
        who && (self.types.is_empty() || self.types.contains(&f.q_type))
            && (self.channels.is_empty() || self.channels.contains(&f.channel))
            && match self.angry.as_str() {
                "yes" => f.angry,
                "no" => !f.angry,
                _ => true,
            }
            && (self.wait_min <= 0.0 || f.wait_min.is_some_and(|w| w >= self.wait_min))
            && (self.tags.is_empty() || self.tags.iter().any(|t| f.tags.contains(t)))
    }
}

/// The rules used while the user has saved none: my open conversations, and angry ones nobody answers.
pub fn default_rules() -> Vec<TaskRule> {
    vec![
        TaskRule {
            id: "mine".into(),
            mine: true,
            ..Default::default()
        },
        TaskRule {
            id: "angry".into(),
            unassigned: true,
            angry: "yes".into(),
            priority: "urgent".into(),
            due_hours: 4.0,
            ..Default::default()
        },
    ]
}

/// What a rule and the task text need from one conversation.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub id: String,
    pub source: String,
    pub ext_id: String,
    pub channel: String,
    pub created_at: String,
    pub closed: bool,
    pub mine: bool,
    pub assigned: bool,
    pub angry: bool,
    pub q_type: String,
    pub tags: Vec<String>,
    pub wait_min: Option<f64>,
    pub customer: String,
    pub subject: String,
    pub first_text: String,
    /// The customer's messages, first ones first.
    pub customer_text: String,
    pub summary: String,
    pub sent_in: String,
    /// AI properties are in (or never will be, when no types are set).
    pub ready: bool,
    pub prev: i64,
}

/// One saved link between a conversation and its task.
#[derive(Clone, Debug, Default)]
pub struct Link {
    pub rule: String,
    pub task_ref: String,
    pub sent: Value,
    pub closed: bool,
    /// The capture may have made a task the reply did not name: look it up by the key before making another.
    pub pending: bool,
    pub created_at: String,
    pub draft: String,
}

/// What a pass writes for one conversation.
#[derive(Clone, Debug, Default)]
pub struct Save<'a> {
    pub rule: &'a str,
    pub task_ref: &'a str,
    pub sent: &'a Value,
    pub draft: Option<&'a str>,
    pub closed: bool,
    /// Why the task was closed: `closed` (the conversation ended) or `unmatched` (no rule takes it now).
    pub reason: &'a str,
    pub pending: bool,
    pub due_at: Option<&'a str>,
    pub error: Option<&'a str>,
}

/// The key a task carries in its body, to find it again: `cx:<source>:<id>`.
pub fn key(ticket: &str) -> String {
    format!("cx:{ticket}")
}

/// Recent conversations (started or changed in the last hours) and the ones that already have a task.
pub fn facts(
    conn: &Connection,
    me: &str,
    at: NaiveDateTime,
    ai_needed: bool,
) -> Result<Vec<Facts>, String> {
    let since = fmt(at - Duration::hours(LOOKBACK_HOURS));
    let sql = "SELECT t.id, t.source, t.ext_id, t.channel, t.created_at, t.close_eff, coalesce(acc.person, ''), coalesce(acc.kind, ''), \
coalesce(a.angry, 0), coalesce(a.q_type, ''), t.tags, coalesce(t.customer_name, ''), t.subject, coalesce(a.summary, '{}'), coalesce(a.sent_in, ''), \
a.ticket IS NOT NULL, \
(SELECT count(*) FROM cx_tickets p WHERE t.customer_key <> '' AND p.customer_key = t.customer_key AND p.created_at < t.created_at), \
(SELECT m.sender FROM cx_messages m WHERE m.ticket = t.id ORDER BY m.seq DESC LIMIT 1), \
(SELECT m.at FROM cx_messages m WHERE m.ticket = t.id ORDER BY m.seq DESC LIMIT 1), \
(SELECT m.text FROM cx_messages m WHERE m.ticket = t.id AND m.sender = 'customer' ORDER BY m.seq LIMIT 1), \
coalesce(acc.excluded, 0), \
(SELECT group_concat(m.text, char(10)) FROM (SELECT text FROM cx_messages WHERE ticket = t.id AND sender = 'customer' ORDER BY seq LIMIT 8) m) \
FROM cx_tickets t LEFT JOIN cx_ai a ON a.ticket = t.id LEFT JOIN cx_accounts acc ON acc.id = t.agent_account \
WHERE t.inbound = 1 AND (t.created_at >= ?1 OR t.updated_at >= ?1 OR t.id IN (SELECT ticket FROM cx_task_links)) ORDER BY t.created_at";
    let mut st = conn.prepare(sql).map_err(|e| e.to_string())?;
    let now_s = fmt(at);
    let rows = st
        .query_map([&since], |r| {
            let close: Option<String> = r.get(5)?;
            let person: String = r.get(6)?;
            let kind: String = r.get(7)?;
            let excluded: i64 = r.get(20)?;
            let summary: String = r.get(13)?;
            let last_sender: Option<String> = r.get(17)?;
            let last_at: Option<String> = r.get(18)?;
            let s: Value = serde_json::from_str(&summary).unwrap_or(json!({}));
            let wait = match (last_sender.as_deref(), last_at.as_deref()) {
                (Some("customer"), Some(a)) => {
                    crate::cx::util::minutes(a, &now_s).map(|m| m.max(0.0))
                }
                _ => None,
            };
            Ok(Facts {
                id: r.get(0)?,
                source: r.get(1)?,
                ext_id: r.get(2)?,
                channel: r.get(3)?,
                created_at: r.get(4)?,
                closed: close.is_some_and(|c| c <= now_s),
                mine: !me.is_empty() && person == me,
                assigned: !person.is_empty() && excluded == 0 && kind != "bot" && kind != "system",
                angry: r.get::<_, i64>(8)? == 1,
                q_type: r.get(9)?,
                tags: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
                customer: r.get(11)?,
                subject: r.get(12)?,
                summary: s["ask"].as_str().unwrap_or_default().to_string(),
                sent_in: r.get(14)?,
                ready: r.get::<_, bool>(15)? || !ai_needed,
                prev: r.get(16)?,
                first_text: r.get::<_, Option<String>>(19)?.unwrap_or_default(),
                customer_text: r.get::<_, Option<String>>(21)?.unwrap_or_default(),
                wait_min: wait,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn link(conn: &Connection, ticket: &str) -> Option<Link> {
    conn.query_row(
        "SELECT rule, task_ref, sent, closed, pending, created_at, draft FROM cx_task_links WHERE ticket = ?",
        [ticket],
        |r| {
            Ok(Link {
                rule: r.get(0)?,
                task_ref: r.get(1)?,
                sent: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(json!({})),
                closed: r.get::<_, i64>(3)? == 1,
                pending: r.get::<_, i64>(4)? == 1,
                created_at: r.get(5)?,
                draft: r.get(6)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

pub fn put_link(conn: &Connection, ticket: &str, v: &Save) -> Result<(), String> {
    let at = fmt(crate::cx::util::now_local());
    conn.execute(
        "INSERT INTO cx_task_links (ticket, rule, task_ref, title, sent, draft, closed, due, priority, created_at, updated_at, error, due_at, reason, pending)
VALUES (?1, ?2, ?3, ?4, ?5, coalesce(?6, ''), ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?13, ?14)
ON CONFLICT(ticket) DO UPDATE SET rule = excluded.rule, task_ref = excluded.task_ref, title = excluded.title, sent = excluded.sent,
draft = coalesce(?6, cx_task_links.draft), closed = excluded.closed, due = excluded.due, priority = excluded.priority,
updated_at = excluded.updated_at, error = excluded.error, due_at = excluded.due_at, reason = excluded.reason, pending = excluded.pending",
        params![
            ticket,
            v.rule,
            v.task_ref,
            v.sent["title"].as_str().unwrap_or_default(),
            v.sent.to_string(),
            v.draft,
            v.closed as i64,
            v.sent["due"].as_str(),
            v.sent["priority_level"].as_str().unwrap_or_default(),
            at,
            v.error,
            v.due_at,
            v.reason,
            v.pending as i64
        ],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// When a task is due: `hours` after the conversation started (local `YYYY-MM-DDTHH:MM:SS`).
/// The app takes a day only, so the time goes in the body and the overdue check here uses it.
pub fn due_at(created_at: &str, hours: f64) -> Option<String> {
    if hours <= 0.0 {
        return None;
    }
    let t = parse(created_at)?;
    Some(fmt(t + Duration::minutes((hours * 60.0).round() as i64)))
}

/// Words that say what the customer asks about: particles cut, question words and predicates left out.
pub fn content_words(q: &str) -> Vec<String> {
    const SKIP: [&str; 18] = [
        "누가",
        "언제",
        "어디",
        "어떻게",
        "무엇",
        "뭐",
        "아직",
        "진짜",
        "너무",
        "계속",
        "그냥",
        "제가",
        "저는",
        "이거",
        "그거",
        "혹시",
        "지금",
        "다시",
    ];
    const PARTICLES: [&str; 15] = [
        "에서", "으로", "은", "는", "이", "가", "을", "를", "에", "도", "로", "의", "와", "과",
        "만",
    ];
    let mut out = vec![];
    for raw in q.split(|c: char| c.is_whitespace() || ",.?!:;\"'()[]".contains(c)) {
        let w = raw.trim();
        if w.is_empty()
            || ["요", "다", "까", "죠", "네"]
                .iter()
                .any(|e| w.ends_with(e))
            || SKIP.contains(&w)
        {
            continue;
        }
        let mut stem = w.to_string();
        for p in PARTICLES {
            if let Some(x) = stem.strip_suffix(p)
                && x.chars().count() >= 2
            {
                stem = x.to_string();
                break;
            }
        }
        if stem.chars().count() >= 2 && !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

/// A passage answers the question when it holds most of what the question is about (three in five).
pub fn covers(question: &str, passage: &str) -> bool {
    let words = content_words(question);
    if words.is_empty() {
        return false;
    }
    let hit = words
        .iter()
        .filter(|w| passage.contains(w.as_str()))
        .count();
    hit * 5 >= words.len() * 3
}

/// The conversation in its help desk, when the source has a web page for it.
pub fn source_url(source: &str, ext_id: &str, domain: &str) -> Option<String> {
    let d = domain.trim();
    match source {
        "zendesk" if !d.is_empty() => {
            Some(format!("https://{d}.zendesk.com/agent/tickets/{ext_id}"))
        }
        "freshdesk" if !d.is_empty() => {
            Some(format!("https://{d}.freshdesk.com/a/tickets/{ext_id}"))
        }
        "channeltalk" => Some(format!("https://desk.channel.io/#/user_chats/{ext_id}")),
        _ => None,
    }
}

/// The fields of `want` that differ from what was sent last time.
pub fn changed(sent: &Value, want: &Value) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    if let Some(w) = want.as_object() {
        for (k, v) in w {
            if sent.get(k) != Some(v) {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

/// The task reference in an app reply.
pub fn task_ref(r: &Value) -> Option<String> {
    r["ref"]
        .as_str()
        .or(r["id"].as_str())
        .or(r["item"]["ref"].as_str())
        .map(String::from)
}

/// `error.task_forbidden` when the app refused the scope, else `error.task_failed`.
pub fn error_key(e: &str) -> &'static str {
    if e.to_lowercase().contains("forbidden") {
        "error.task_forbidden"
    } else {
        "error.task_failed"
    }
}

/// Per rule: tasks made today and the last pass that looked at the rule.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub at: Option<String>,
    pub error: Option<String>,
    pub rules: BTreeMap<String, String>,
}

/// Open, made today and overdue tasks (due time before `now`), and today's count per rule.
pub fn counts(
    conn: &Connection,
    today: &str,
    now_s: &str,
) -> (i64, i64, i64, BTreeMap<String, i64>) {
    let one = |sql: &str| -> i64 {
        conn.query_row(sql, params![today, now_s], |r| r.get(0))
            .unwrap_or(0)
    };
    let open = one(
        "SELECT count(*) FROM cx_task_links WHERE closed = 0 AND task_ref <> '' AND ?1 = ?1 AND ?2 = ?2",
    );
    let made = one(
        "SELECT count(*) FROM cx_task_links WHERE task_ref <> '' AND substr(created_at, 1, 10) = ?1 AND ?2 = ?2",
    );
    let late = one(
        "SELECT count(*) FROM cx_task_links WHERE closed = 0 AND task_ref <> '' AND due_at IS NOT NULL AND due_at < ?2 AND ?1 = ?1",
    );
    let mut by = BTreeMap::new();
    if let Ok(mut st) = conn.prepare(
        "SELECT rule, count(*) FROM cx_task_links WHERE task_ref <> '' AND substr(created_at, 1, 10) = ? GROUP BY rule",
    ) && let Ok(rows) = st.query_map([today], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
    {
        for (k, v) in rows.flatten() {
            by.insert(k, v);
        }
    }
    (open, made, late, by)
}
