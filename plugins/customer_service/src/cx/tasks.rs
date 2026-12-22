//! Conversations that become tasks.
//!
//! A rule picks open conversations (my account, no agent, type, channel, angry, minutes without a reply, tag) and sets
//! the priority and due date. The task lives in `cx_task_links`, one per conversation, with whose turn it is: the
//! customer wrote last (`reply`) or an agent did (`wait`). It ends when the conversation ends or a person finishes it,
//! and a newer customer message opens it again. Finishing it never closes the conversation in the help desk.
//! With `to_app` the task is also made in the app (`app.capture`), kept up to date (`app.update`, only fields nobody
//! edited there) and moved (`app.move`). `app.finish` is a person-only action, so it is never used here.
use crate::cx::util::{fmt, parse};
use chrono::{Duration, NaiveDateTime};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const PRIORITIES: [&str; 5] = ["urgent", "high", "medium", "low", "none"];
pub const ANGRY: [&str; 3] = ["any", "yes", "no"];
/// Tasks one pass makes in the app, so a first pass over a large history does not flood it.
pub const MAX_NEW: usize = 40;
/// Drafts one pass writes, and model attempts one customer message gets.
pub const MAX_DRAFTS: usize = 6;
pub const DRAFT_TRIES: i64 = 3;
/// Tasks read back from the app per pass.
pub const MAX_CHECKS: usize = 300;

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
    /// Also make the task in the app.
    pub to_app: bool,
    /// The app gets only conversations whose customer wrote after this: what was here when the switch was turned on
    /// stays in the plugin. Set by the plugin, never by the screen.
    pub app_since: String,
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
            to_app: false,
            app_since: String::new(),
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
        self.fits(f) && (self.wait_min <= 0.0 || f.wait_min.is_some_and(|w| w >= self.wait_min))
    }

    /// Whether this rule makes a new task in the app for it.
    pub fn sends(&self, f: &Facts) -> bool {
        self.to_app && self.matches(f) && f.last_customer_at > self.app_since
    }

    /// Whether both take the same conversations to the app.
    fn same_reach(&self, o: &TaskRule) -> bool {
        (self.enabled, self.to_app, self.mine, self.unassigned)
            == (o.enabled, o.to_app, o.mine, o.unassigned)
            && (&self.types, &self.channels, &self.tags) == (&o.types, &o.channels, &o.tags)
            && self.angry == o.angry
            && self.wait_min == o.wait_min
    }

    /// `matches` without the waiting time: an answered conversation leaves that part, not the rule.
    pub fn fits(&self, f: &Facts) -> bool {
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
            && (self.tags.is_empty() || self.tags.iter().any(|t| f.tags.contains(t)))
    }
}

/// Sets `app_since` of rules about to be saved: a rule that takes the same as before keeps its own, any other that
/// sends to the app starts at `since`.
pub fn mark_since(rules: &mut [TaskRule], old: &[TaskRule], since: &str) {
    for r in rules.iter_mut() {
        r.app_since = if !(r.enabled && r.to_app) {
            String::new()
        } else {
            old.iter()
                .find(|o| o.id == r.id && o.same_reach(r))
                .map_or_else(|| since.to_string(), |o| o.app_since.clone())
        };
    }
}

/// Where the app's tasks start when a switch is turned on: after the newest customer message known here, so nothing
/// that is here goes over. With little or no data it is three days back, for the first sync.
pub fn since_now(conn: &Connection, at: NaiveDateTime) -> String {
    let newest: String = conn
        .query_row(
            "SELECT max(coalesce((SELECT max(at) FROM cx_messages WHERE sender = 'customer'), ''), \
coalesce((SELECT max(created_at) FROM cx_tickets), ''))",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    newest.min(fmt(at)).max(fmt(at - Duration::hours(72)))
}

/// Whether the app's task should be open while the plugin's is.
pub fn app_on(rules: &[TaskRule], f: &Facts, l: &Link) -> bool {
    // Ended, but a person holds it open: no rule can say anything about it.
    if l.by_hand || f.closed {
        return l.app_on;
    }
    // The angry rule of 0.2.0 has another name while the user has saved no rules.
    let kept = |r: &TaskRule| {
        !l.keep_rule.is_empty()
            && (r.id == l.keep_rule || l.keep_rule == "angry" && r.id == "upset")
    };
    rules
        .iter()
        .any(|r| r.fits(f) && (kept(r) || l.app_on && r.to_app) || r.sends(f))
}

pub fn rank(priority: &str) -> usize {
    PRIORITIES
        .iter()
        .position(|p| *p == priority)
        .unwrap_or(PRIORITIES.len())
}

/// The rule a conversation gets: the highest priority among the matching ones, the first of those.
pub fn pick<'a>(rules: &'a [TaskRule], f: &Facts) -> Option<&'a TaskRule> {
    rules
        .iter()
        .filter(|r| r.matches(f))
        .min_by_key(|r| rank(&r.priority))
}

/// Every open conversation, so nothing is missed without choosing an account or having types.
pub fn open_rule() -> TaskRule {
    TaskRule {
        id: "open".into(),
        ..Default::default()
    }
}

/// The rules used while the user has saved none. None of them makes tasks in the app.
pub fn default_rules() -> Vec<TaskRule> {
    vec![
        TaskRule {
            id: "upset".into(),
            angry: "yes".into(),
            priority: "urgent".into(),
            due_hours: 4.0,
            ..Default::default()
        },
        TaskRule {
            id: "waiting".into(),
            wait_min: 30.0,
            priority: "high".into(),
            ..Default::default()
        },
        TaskRule {
            id: "mine".into(),
            mine: true,
            ..Default::default()
        },
        open_rule(),
    ]
}

/// Rules saved by 0.2.0 (no `to_app`): its default rules stay in the plugin, the user's own keep going to the app,
/// and the rule for every open conversation is added. `None` when the rules are already in the new form.
pub fn upgrade_rules(raw: &[Value]) -> Option<Vec<TaskRule>> {
    if raw.is_empty() || raw.iter().all(|r| r.get("to_app").is_some()) {
        return None;
    }
    let mut out: Vec<TaskRule> = raw
        .iter()
        .filter_map(|v| {
            let mut r: TaskRule = serde_json::from_value(v.clone()).ok()?;
            if v.get("to_app").is_none() {
                r.to_app = !["mine", "angry"].contains(&r.id.as_str());
            }
            Some(r)
        })
        .collect();
    if !out.iter().any(|r| r.id == "open") {
        out.push(open_rule());
    }
    Some(out)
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
    /// When the help desk ended it. Empty while open, and when only silence ended it.
    pub ended_at: String,
    pub mine: bool,
    pub assigned: bool,
    pub angry: bool,
    pub q_type: String,
    pub tags: Vec<String>,
    pub wait_min: Option<f64>,
    pub customer: String,
    pub subject: String,
    /// The customer's messages, first ones first.
    pub customer_text: String,
    pub summary: String,
    pub sent_in: String,
    pub prev: i64,
    /// The customer wrote last (or nobody has answered yet).
    pub reply: bool,
    pub last_customer_at: String,
    pub url: String,
    /// The customer started it or has written since: it can become a task.
    pub ours: bool,
}

/// One saved task.
#[derive(Clone, Debug, Default)]
pub struct Link {
    pub ticket: String,
    pub rule: String,
    pub task_ref: String,
    pub title: String,
    pub sent: Value,
    pub draft: String,
    pub closed: bool,
    pub priority: String,
    pub due_at: Option<String>,
    pub pending: bool,
    pub pending_at: String,
    pub in_app: bool,
    pub app_on: bool,
    pub by_hand: bool,
    pub keep_rule: String,
    pub reply: bool,
    pub last_customer_at: String,
    pub base_at: String,
    pub done_by: String,
    pub seen_at: String,
    pub again: bool,
    pub hold: bool,
    pub hold_end: String,
    pub draft_edited: bool,
    pub draft_for: String,
    pub draft_tries: i64,
    pub memo: String,
    pub app_status: String,
    pub app_seen: Value,
}

/// The key a task carries in its body, to find it again: `cx:<source>:<id>`.
pub fn key(ticket: &str) -> String {
    format!("cx:{ticket}")
}

/// Whether `text` holds this key and not a longer one that starts with it.
pub fn has_key(text: &str, key: &str) -> bool {
    text.match_indices(key).any(|(i, _)| {
        !text[i + key.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// Which conversations to read.
pub enum Which<'a> {
    /// Open ones, however old, and the ones with an open task.
    Live,
    Ids(&'a [String]),
}

pub fn facts(
    conn: &Connection,
    me: &str,
    at: NaiveDateTime,
    which: Which,
) -> Result<Vec<Facts>, String> {
    let (cond, arg) = match which {
        Which::Live => (
            "t.id IN (SELECT id FROM cx_tickets WHERE close_eff IS NULL UNION SELECT ticket FROM cx_task_links WHERE closed = 0) AND ?1 = ?1",
            String::new(),
        ),
        Which::Ids(ids) => (
            "t.id IN (SELECT value FROM json_each(?1))",
            json!(ids).to_string(),
        ),
    };
    let sql = format!(
        "SELECT t.id, t.source, t.ext_id, t.channel, t.created_at, t.close_eff, coalesce(acc.person, ''), coalesce(acc.kind, ''), \
coalesce(a.angry, 0), coalesce(a.q_type, ''), t.tags, coalesce(t.customer_name, ''), t.subject, coalesce(a.summary, '{{}}'), coalesce(a.sent_in, ''), \
coalesce(acc.excluded, 0), \
(SELECT count(*) FROM cx_tickets p WHERE t.customer_key <> '' AND p.customer_key = t.customer_key AND p.created_at < t.created_at), \
(SELECT m.sender FROM cx_messages m WHERE m.ticket = t.id AND m.sender IN ('customer', 'agent') ORDER BY m.seq DESC LIMIT 1), \
(SELECT m.at FROM cx_messages m WHERE m.ticket = t.id AND m.sender = 'customer' ORDER BY m.seq DESC LIMIT 1), \
(SELECT group_concat(m.text, char(10)) FROM (SELECT text FROM cx_messages WHERE ticket = t.id AND sender = 'customer' ORDER BY seq LIMIT 8) m), \
t.inbound, t.first_response_at IS NOT NULL, t.url, \
CASE WHEN t.closed_at IS NULL THEN '' ELSE coalesce(t.resolved_at, t.closed_at) END \
FROM cx_tickets t LEFT JOIN cx_ai a ON a.ticket = t.id LEFT JOIN cx_accounts acc ON acc.id = t.agent_account \
WHERE {cond} ORDER BY t.created_at"
    );
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let now_s = fmt(at);
    let rows = st
        .query_map([&arg], |r| {
            let close: Option<String> = r.get(5)?;
            let person: String = r.get(6)?;
            let kind: String = r.get(7)?;
            let excluded: i64 = r.get(15)?;
            let summary: String = r.get(13)?;
            let created: String = r.get(4)?;
            let last_sender: Option<String> = r.get(17)?;
            let last_customer: Option<String> = r.get(18)?;
            let inbound = r.get::<_, i64>(20)? == 1;
            let s: Value = serde_json::from_str(&summary).unwrap_or(json!({}));
            // Without messages (a file with no text), an answered conversation waits for the customer.
            let reply = match last_sender.as_deref() {
                Some(x) => x == "customer",
                None => inbound && !r.get::<_, bool>(21)?,
            };
            let last_customer_at = last_customer.unwrap_or_else(|| created.clone());
            let wait = reply
                .then(|| crate::cx::util::minutes(&last_customer_at, &now_s).map(|m| m.max(0.0)))
                .flatten();
            // A conversation the agent started is a task only once the customer answers.
            let ours = inbound || reply;
            Ok(Facts {
                ours,
                id: r.get(0)?,
                source: r.get(1)?,
                ext_id: r.get(2)?,
                channel: r.get(3)?,
                created_at: created,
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
                prev: r.get(16)?,
                customer_text: r.get::<_, Option<String>>(19)?.unwrap_or_default(),
                wait_min: wait,
                reply,
                last_customer_at,
                url: r.get(22)?,
                ended_at: r.get(23)?,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// Tasks by a condition over `cx_task_links` (as `l`).
pub fn links(conn: &Connection, cond: &str, arg: &str) -> Result<Vec<Link>, String> {
    let mut st = conn
        .prepare(&format!(
            "SELECT ticket, rule, task_ref, title, sent, draft, closed, priority, due_at, pending, pending_at, in_app, turn, \
last_customer_at, base_at, done_by, seen_at, again, hold, draft_edited, draft_for, app_status, app_seen, draft_tries, memo, app_on, by_hand, keep_rule, hold_end \
FROM cx_task_links l WHERE ({cond}) AND ?1 = ?1"
        ))
        .map_err(|e| e.to_string())?;
    let obj = |s: String| serde_json::from_str(&s).unwrap_or(json!({}));
    let flag = |r: &rusqlite::Row, i: usize| r.get::<_, i64>(i).map(|v| v == 1);
    let rows = st
        .query_map([arg], |r| {
            Ok(Link {
                ticket: r.get(0)?,
                rule: r.get(1)?,
                task_ref: r.get(2)?,
                title: r.get(3)?,
                sent: obj(r.get(4)?),
                draft: r.get(5)?,
                closed: flag(r, 6)?,
                priority: r.get(7)?,
                due_at: r.get(8)?,
                pending: flag(r, 9)?,
                pending_at: r.get(10)?,
                in_app: flag(r, 11)?,
                reply: r.get::<_, String>(12)? != "wait",
                last_customer_at: r.get(13)?,
                base_at: r.get(14)?,
                done_by: r.get(15)?,
                seen_at: r.get(16)?,
                again: flag(r, 17)?,
                hold: flag(r, 18)?,
                draft_edited: flag(r, 19)?,
                draft_for: r.get(20)?,
                app_status: r.get(21)?,
                app_seen: obj(r.get(22)?),
                draft_tries: r.get(23)?,
                memo: r.get(24)?,
                app_on: flag(r, 25)?,
                by_hand: flag(r, 26)?,
                keep_rule: r.get(27)?,
                hold_end: r.get(28)?,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn link(conn: &Connection, ticket: &str) -> Option<Link> {
    links(conn, "l.ticket = ?1", ticket).ok()?.pop()
}

/// Writes some columns of one task: `(column, value)`. Columns are fixed names, never input.
pub fn set(
    conn: &Connection,
    ticket: &str,
    cols: &[(&str, &dyn rusqlite::ToSql)],
) -> Result<(), String> {
    let at = fmt(crate::cx::util::now_local());
    let list: Vec<String> = cols.iter().map(|(c, _)| format!("{c} = ?")).collect();
    let mut args: Vec<&dyn rusqlite::ToSql> = cols.iter().map(|(_, v)| *v).collect();
    args.push(&at);
    args.push(&ticket);
    conn.execute(
        &format!(
            "UPDATE cx_task_links SET {}, updated_at = ? WHERE ticket = ?",
            list.join(", ")
        ),
        args.as_slice(),
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn add(conn: &Connection, l: &Link) -> Result<(), String> {
    let at = fmt(crate::cx::util::now_local());
    conn.execute(
        "INSERT OR IGNORE INTO cx_task_links (ticket, rule, task_ref, title, priority, due_at, in_app, app_on, turn, last_customer_at, base_at, created_at, updated_at) \
VALUES (?1, ?2, '', ?3, ?4, ?5, ?6, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![
            l.ticket,
            l.rule,
            l.title,
            l.priority,
            l.due_at,
            l.in_app as i64,
            turn(l.reply),
            l.last_customer_at,
            l.base_at,
            at
        ],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn turn(reply: bool) -> &'static str {
    if reply { "reply" } else { "wait" }
}

/// A line that only greets: nothing is left once greetings, names of politeness and marks are taken out.
pub fn is_greeting(line: &str) -> bool {
    const PHRASES: [&str; 34] = [
        "안녕하세요",
        "안녕하십니까",
        "안녕하세용",
        "안녕",
        "반갑습니다",
        "문의드립니다",
        "문의드려요",
        "문의드릴게요",
        "문의합니다",
        "문의할게요",
        "문의 있습니다",
        "문의있습니다",
        "문의 드립니다",
        "문의 드려요",
        "수고하십니다",
        "수고많으십니다",
        "수고 많으십니다",
        "수고하세요",
        "저기요",
        "여보세요",
        "good morning",
        "good afternoon",
        "good evening",
        "hello",
        "hey",
        "hi there",
        "hi",
        "こんにちは",
        "お世話になっております",
        "你好",
        "您好",
        "hola",
        "bonjour",
        "olá",
    ];
    let mut s = line.to_lowercase();
    for p in PHRASES {
        if p.is_ascii() {
            // Whole words only: `hi` is not part of `shipping`.
            s = format!(" {} ", s.replace(|c: char| c.is_ascii_punctuation(), " "));
            s = s.replace(&format!(" {p} "), " ");
        } else {
            s = s.replace(p, " ");
        }
    }
    s.chars().filter(|c| c.is_alphanumeric()).count() < 2
}

/// The line that asks something, for a title; else the first that says something.
pub fn headline(text: &str) -> Option<&str> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !is_greeting(l));
    lines
        .clone()
        .find(|l| l.contains(['?', '？']) && !only_a_reply(l))
        .or_else(|| lines.next())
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
    const SKIP_EN: [&str; 30] = [
        "how", "what", "when", "where", "which", "who", "why", "does", "did", "are", "is", "was",
        "the", "and", "for", "you", "your", "have", "has", "can", "could", "would", "will", "with",
        "this", "that", "please", "long", "take", "get",
    ];
    const PARTICLES: [&str; 15] = [
        "에서", "으로", "은", "는", "이", "가", "을", "를", "에", "도", "로", "의", "와", "과",
        "만",
    ];
    let mut out = vec![];
    for raw in q.split(|c: char| c.is_whitespace() || ",.?!:;\"'()[]~".contains(c)) {
        let w = raw.trim();
        if w.is_empty()
            || ["요", "다", "까", "죠", "네"]
                .iter()
                .any(|e| w.ends_with(e))
            || SKIP.contains(&w)
            || SKIP_EN.contains(&w.to_lowercase().as_str())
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
    let passage = passage.to_lowercase();
    let hit = words
        .iter()
        .filter(|w| passage.contains(w.to_lowercase().as_str()))
        .count();
    hit * 5 >= words.len() * 3
}

/// A word that asks for a reply without saying about what, or a number to reach the customer at.
fn only_a_reply(w: &str) -> bool {
    const WORDS: [&str; 16] = [
        "연락", "답변", "답장", "회신", "전화", "확인", "부탁", "빨리", "빠른", "처리", "call",
        "reply", "answer", "contact", "back", "asap",
    ];
    !w.chars().any(char::is_alphabetic) || WORDS.iter().any(|x| w.to_lowercase().starts_with(x))
}

/// What a message asks: its question or request sentences, each with the sentence before when it names nothing
/// itself (`니트를 주문했어요. 언제 와요?`). Without such a sentence, every sentence that names something.
pub fn asks(text: &str) -> Vec<String> {
    const ENDS: [&str; 17] = [
        "까요",
        "나요",
        "가요",
        "까",
        "래요",
        "주세요",
        "주십시오",
        "싶어요",
        "싶습니다",
        "바랍니다",
        "부탁드려요",
        "부탁드립니다",
        "부탁해요",
        "돼요",
        "되요",
        "ますか",
        "ください",
    ];
    const STARTS: [&str; 12] = [
        "how ", "what ", "when ", "where ", "why ", "can ", "could ", "do ", "does ", "is ",
        "please ", "i want ",
    ];
    let mut all: Vec<(String, bool)> = vec![];
    let mut cur = String::new();
    for c in text.chars().chain(['\n']) {
        let stop = matches!(c, '\n' | '.' | '?' | '!' | '？' | '！' | '。');
        if !stop {
            cur.push(c);
            continue;
        }
        let s = cur
            .trim()
            .trim_end_matches(['~', '^', 'ㅠ', 'ㅜ', 'ㅎ', 'ㅋ', ' ']);
        if !s.is_empty() && !is_greeting(s) {
            let low = s.to_lowercase();
            let ask = matches!(c, '?' | '？')
                || ENDS.iter().any(|e| s.ends_with(e))
                || STARTS.iter().any(|x| low.starts_with(x));
            all.push((s.to_string(), ask));
        }
        cur.clear();
    }
    let mut out = vec![];
    for (i, (s, ask)) in all.iter().enumerate() {
        if !ask {
            continue;
        }
        let words = content_words(s);
        if i > 0 && words.is_empty() {
            out.push(format!("{} {s}", all[i - 1].0));
        } else if i > 0 && words.iter().all(|w| only_a_reply(w)) {
            // `Call me at ...` asks for an answer to what was said before.
            out.push(all[i - 1].0.clone());
        } else {
            out.push(s.clone());
        }
    }
    if out.is_empty() {
        out = all.into_iter().map(|(s, _)| s).collect();
    }
    out
}

/// A passage may back a draft when it answers one of the things the message asks.
pub fn answers(text: &str, passage: &str) -> bool {
    asks(text).iter().any(|q| covers(q, passage))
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
    let one =
        |sql: &str, arg: &str| -> i64 { conn.query_row(sql, [arg], |r| r.get(0)).unwrap_or(0) };
    let open = one(
        "SELECT count(*) FROM cx_task_links WHERE closed = 0 AND ?1 = ?1",
        "",
    );
    let made = one(
        "SELECT count(*) FROM cx_task_links WHERE substr(created_at, 1, 10) = ?1",
        today,
    );
    let late = one(
        "SELECT count(*) FROM cx_task_links WHERE closed = 0 AND due_at IS NOT NULL AND due_at < ?1",
        now_s,
    );
    let mut by = BTreeMap::new();
    if let Ok(mut st) = conn.prepare(
        "SELECT rule, count(*) FROM cx_task_links WHERE substr(created_at, 1, 10) = ? GROUP BY rule",
    ) && let Ok(rows) = st.query_map([today], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
    {
        for (k, v) in rows.flatten() {
            by.insert(k, v);
        }
    }
    (open, made, late, by)
}
