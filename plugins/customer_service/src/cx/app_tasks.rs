//! Tasks from conversations: the rules, the to-do list, what a person does with a task, and the pass that keeps both
//! the plugin's list and the app's tasks right (see `cx::tasks`).
use super::*;
use crate::cx::tasks::{Facts, Link, State, Which};
use crate::cx::util::{fmt, mask_text};
use rusqlite::params;

/// How a draft and its basis are kept in one column.
const SEP: char = '\u{1f}';

const DRAFT_SYSTEM: &str = "You draft a reply an agent can send to a customer. Use only the passages given: they are \
the team's FAQ and reply scripts. Write in the customer's language, in two to five short sentences, polite and concrete. \
Answer what the customer asks now: their messages may greet, explain and ask over several lines. When the passages answer \
only part of it, answer that part and leave the rest out. When no passage answers any of it, set found to false and leave reply empty. \
Set used to the number of the passage you relied on. Never invent policies, dates or amounts.";

fn draft_schema() -> Value {
    json!({ "type": "object", "properties": { "found": { "type": "boolean" }, "reply": { "type": "string" }, "used": { "type": "integer" } },
            "required": ["found", "reply", "used"], "additionalProperties": false })
}

/// A drafted reply and the document it rests on.
#[derive(Default)]
pub(super) struct Draft {
    pub reply: String,
    pub basis: String,
}

/// Searches the documents section; tests answer with fixed passages.
pub type DocsHook = Arc<dyn Fn(&str) -> Vec<Value> + Send + Sync>;

/// Why a call to the app did not work.
fn missing(e: &str) -> bool {
    e.to_lowercase().contains("not found")
}

impl App {
    /// Rules saved by an older release, brought to the current form once.
    pub(super) fn upgrade_rules(&self) {
        let store = self.store();
        let raw: Vec<Value> = store
            .kv::<Option<Vec<Value>>>("cx.task_rules")
            .unwrap_or_default();
        if let Some(mut rules) = auto::upgrade_rules(&raw)
            && let Ok(conn) = store.conn()
        {
            // What 0.2.0 left out of the app stays out of it.
            auto::mark_since(&mut rules, &[], &auto::since_now(&conn, now_local()));
            let _ = store.put_kv("cx.task_rules", &Some(rules));
        }
    }

    pub(super) fn task_rules(&self) -> (Vec<TaskRule>, bool) {
        let saved: Option<Vec<TaskRule>> = self.store().kv("cx.task_rules");
        match saved {
            Some(r) => (r, false),
            None => (auto::default_rules(), true),
        }
    }

    pub(super) fn task_rules_view(&self) -> Value {
        let store = self.store();
        let (rules, default) = self.task_rules();
        let state: State = store.kv("cx.task_state");
        let at = now_local();
        let today = at.format("%Y-%m-%d").to_string();
        let by = store
            .conn()
            .map(|c| auto::counts(&c, &today, &fmt(at)).3)
            .unwrap_or_default();
        let rows: Vec<Value> = rules
            .iter()
            .map(|r| {
                json!({ "rule": r, "today": by.get(&r.id).copied().unwrap_or(0), "last_run": state.rules.get(&r.id) })
            })
            .collect();
        let me = store.kv::<String>("cx.me");
        let me_name = store
            .people()
            .into_iter()
            .find(|p| p.id == me)
            .map(|p| p.name);
        json!({ "rules": rows, "default": default, "me": me, "me_name": me_name, "people": store.people(),
                "types": store.types().q_type, "channels": CHANNELS, "priorities": auto::PRIORITIES,
                "state": state })
    }

    pub(super) fn save_task_rules(&self, a: &Value) -> Rpc {
        let mut rules: Vec<TaskRule> =
            serde_json::from_value(a["rules"].clone()).map_err(|_| user("error.bad_task_rule"))?;
        if rules.len() > 30 {
            return Err(user("error.bad_task_rule"));
        }
        for r in rules.iter_mut() {
            r.clean();
            if r.id.is_empty() {
                r.id = new_id();
            }
        }
        let store = self.store();
        let since = auto::since_now(&store.conn().map_err(internal)?, now_local());
        auto::mark_since(&mut rules, &self.task_rules().0, &since);
        store
            .put_kv("cx.task_rules", &Some(rules))
            .map_err(|_| user("error.storage"))?;
        Ok(self.task_rules_view())
    }

    /// The tasks made from conversations: overdue first, then urgent, then the nearest due time, then the newest
    /// conversation. `at` is when the customer wrote in, `made_at` when the task was made.
    pub(super) fn auto_tasks(&self, a: &Value) -> Value {
        let store = self.store();
        let Ok(conn) = store.conn() else {
            return json!({ "rows": [], "open": 0, "today": 0, "late": 0 });
        };
        let at = now_local();
        let (today, now_s) = (at.format("%Y-%m-%d").to_string(), fmt(at));
        let (open, made, late, _) = auto::counts(&conn, &today, &now_s);
        let (rules, _) = self.task_rules();
        let names: HashMap<String, String> = rules
            .iter()
            .map(|r| (r.id.clone(), r.name.clone()))
            .collect();
        let limit = a["limit"].as_i64().unwrap_or(50).clamp(1, 200);
        let mut rows = vec![];
        if let Ok(mut st) = conn.prepare(
            "SELECT l.ticket, l.rule, l.task_ref, l.title, l.closed, l.due_at, l.priority, l.created_at, l.updated_at, l.error, substr(l.draft, 1, 1) NOT IN ('', char(31)), \
t.channel, coalesce(a.angry, 0), coalesce(t.created_at, l.created_at), l.reason, l.pending \
FROM cx_task_links l LEFT JOIN cx_tickets t ON t.id = l.ticket LEFT JOIN cx_ai a ON a.ticket = l.ticket \
ORDER BY l.closed, (l.closed = 0 AND l.due_at IS NOT NULL AND l.due_at < ?1) DESC, l.priority = 'urgent' DESC, \
l.due_at IS NULL, l.due_at, coalesce(t.created_at, l.created_at) DESC LIMIT ?2",
        ) && let Ok(it) = st.query_map(params![now_s, limit], |r| {
            let rule: String = r.get(1)?;
            let closed = r.get::<_, i64>(4)? == 1;
            let due_at: Option<String> = r.get(5)?;
            let task_ref: String = r.get(2)?;
            let error: Option<String> = r.get(9)?;
            let pending = r.get::<_, i64>(15)? == 1;
            let status = if pending {
                "pending"
            } else if error.is_some() {
                "error"
            } else if closed {
                "closed"
            } else if due_at.as_deref().is_some_and(|d| d < now_s.as_str()) {
                "late"
            } else {
                "open"
            };
            Ok(json!({ "ticket": r.get::<_, String>(0)?, "rule": rule, "rule_name": names.get(&rule), "ref": task_ref,
                "title": r.get::<_, String>(3)?, "status": status, "due_at": due_at, "priority": r.get::<_, String>(6)?,
                "made_at": r.get::<_, String>(7)?, "updated_at": r.get::<_, String>(8)?, "error": error,
                "draft": r.get::<_, bool>(10)?, "channel": r.get::<_, Option<String>>(11)?, "angry": r.get::<_, i64>(12)? == 1,
                "at": r.get::<_, String>(13)?, "reason": r.get::<_, String>(14)? }))
        }) {
            rows = it.flatten().collect();
        }
        let state: State = store.kv("cx.task_state");
        json!({ "rows": rows, "open": open, "today": made, "late": late, "state": state })
    }

    #[cfg(test)]
    pub fn set_docs_hook(&self, h: DocsHook) {
        *self.docs_hook.write().unwrap() = Some(h);
    }

    fn docs_search(&self, q: &str) -> Vec<Value> {
        if let Some(h) = self
            .docs_hook
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return h(q);
        }
        self.host
            .call(
                "docs",
                "search",
                json!({ "query": clip(q, 300), "limit": 4 }),
            )
            .ok()
            .and_then(|v| v["results"].as_array().cloned())
            .unwrap_or_default()
    }

    /// A reply drafted from the FAQ and scripts in the documents section, with the document it rests on. `q` is what
    /// the customer wrote since the last answer. Empty without a passage, or when the passage the model used does not
    /// hold what the customer asks about. `Err` when the model did not answer.
    pub(super) fn draft_reply(&self, q: &str, summary: &str) -> Result<Draft, String> {
        let asked = auto::asks(q);
        if asked.is_empty() {
            return Ok(Draft::default());
        }
        // The question sentences find the passages; greetings and background only blur the search.
        let hits = self.docs_search(&asked.join(" "));
        let passages: Vec<Value> = hits
            .iter()
            .enumerate()
            .map(|(i, h)| json!({ "n": i + 1, "source": h["source"], "text": clip(h["text"].as_str().unwrap_or_default(), 800) }))
            .collect();
        if passages.is_empty() {
            return Ok(Draft::default());
        }
        let input = json!({ "question": clip(q, 1500), "summary": summary, "passages": passages });
        let v = self.model_json(DRAFT_SYSTEM, &input, &draft_schema())?;
        let used = v["used"].as_u64().unwrap_or(1).max(1) as usize - 1;
        let Some(hit) = hits.get(used) else {
            return Ok(Draft::default());
        };
        let reply = clip(v["reply"].as_str().unwrap_or_default().trim(), 1200);
        if !v["found"].as_bool().unwrap_or(false)
            || reply.is_empty()
            || !auto::answers(q, hit["text"].as_str().unwrap_or_default())
        {
            return Ok(Draft::default());
        }
        let mut basis = hit["source"].as_str().unwrap_or_default().to_string();
        if let Some(loc) = hit["loc"].as_str().filter(|l| !l.is_empty()) {
            basis = format!("{basis} {loc}");
        }
        Ok(Draft { reply, basis })
    }

    /// What a task is called: the first line that says something, else the summary, the subject, or that only a file came.
    fn task_text(&self, f: &Facts) -> String {
        let text = auto::headline(&f.customer_text)
            .or(Some(f.summary.as_str()).filter(|x| !x.is_empty()))
            .or(Some(f.subject.as_str()).filter(|x| !x.is_empty()))
            .map(String::from)
            .or_else(|| {
                f.customer_text
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .map(String::from)
            })
            .unwrap_or_else(|| self.t("task.no_text", &[]));
        clip(&mask_text(&text), 60)
    }

    fn task_fields(
        &self,
        f: &Facts,
        l: &Link,
        draft: &Draft,
        domains: &HashMap<String, String>,
    ) -> Value {
        let channel = self.t(&format!("channel.{}", f.channel), &[]);
        let head = if f.q_type.is_empty() {
            channel.clone()
        } else {
            f.q_type.clone()
        };
        let title = self.t("task.title", &[("type", head), ("text", self.task_text(f))]);
        let due_at = l.due_at.clone();
        let mut body = vec![];
        if let Some(d) = &due_at {
            let shown = d
                .get(5..16)
                .unwrap_or(d)
                .replace('T', " ")
                .replace('-', "/");
            body.push(self.t("task.due_at", &[("at", shown)]));
        }
        if !f.summary.is_empty() {
            body.push(self.t("task.summary", &[("text", mask_text(&f.summary))]));
        }
        if !f.q_type.is_empty() {
            body.push(self.t("task.type", &[("type", f.q_type.clone())]));
        }
        body.push(self.t("task.channel", &[("channel", channel)]));
        if !f.sent_in.is_empty() {
            body.push(self.t(
                "task.feeling",
                &[("feeling", self.t(&format!("task.sent.{}", f.sent_in), &[]))],
            ));
        }
        if f.angry {
            body.push(self.t("task.angry", &[]));
        }
        if !f.customer.is_empty() {
            body.push(self.t("task.customer", &[("name", mask_name(&f.customer))]));
        }
        body.push(self.t("task.prev", &[("n", f.prev.to_string())]));
        if !draft.reply.is_empty() {
            body.push(String::new());
            body.push(self.t("task.draft", &[]));
            body.push(mask_text(&draft.reply));
            if !draft.basis.is_empty() {
                body.push(self.t("task.basis", &[("doc", draft.basis.clone())]));
            }
        }
        body.push(String::new());
        let domain = domains
            .get(&f.source)
            .map(String::as_str)
            .unwrap_or_default();
        if let Some(u) = self.origin_url(f, domain) {
            body.push(self.t("task.link", &[("url", u)]));
        }
        body.push(self.t("task.key", &[("key", auto::key(&f.id))]));
        let mut v =
            json!({ "title": title, "body": body.join("\n"), "priority_level": l.priority });
        if let Some(d) = &due_at {
            v["due"] = json!(d.get(..10).unwrap_or(d));
        }
        v
    }

    fn origin_url(&self, f: &Facts, domain: &str) -> Option<String> {
        Some(f.url.clone())
            .filter(|u| !u.is_empty())
            .or_else(|| auto::source_url(&f.source, &f.ext_id, domain))
    }

    /// One pass: the plugin's list first (database only), then drafts, then the app's tasks. A refused scope stops the
    /// app part and is shown as the state; the list and the syncs keep running.
    pub fn sync_tasks(&self) {
        self.sync_links();
        self.sync_drafts();
        self.sync_app();
    }

    fn now_state(&self) -> (Vec<TaskRule>, State) {
        (self.task_rules().0, self.store().kv("cx.task_state"))
    }

    /// Every open conversation a rule takes gets a task, and each task follows its conversation. Writes only changes.
    pub(super) fn sync_links(&self) {
        let _one = lock(&self.linking);
        let store = self.store();
        let Ok(mut conn) = store.conn() else { return };
        let at = now_local();
        let stamp = fmt(at);
        let (rules, mut state) = self.now_state();
        let me = store.kv::<String>("cx.me");
        let Ok(tx) = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        else {
            return;
        };
        let Ok(facts) = auto::facts(&tx, &me, at, Which::Live) else {
            return;
        };
        let links: HashMap<String, Link> = auto::links(
            &tx,
            "l.closed = 0 OR l.ticket IN (SELECT id FROM cx_tickets WHERE close_eff IS NULL)",
            "",
        )
        .unwrap_or_default()
        .into_iter()
        .map(|l| (l.ticket.clone(), l))
        .collect();
        for f in &facts {
            let _ = match links.get(&f.id) {
                Some(l) => self.follow(&tx, f, l, &rules, &stamp),
                None => self.start(&tx, f, &rules),
            };
        }
        if tx.commit().is_err() {
            return;
        }
        state
            .rules
            .retain(|id, _| rules.iter().any(|r| r.id == *id));
        for r in rules.iter().filter(|r| r.enabled) {
            state.rules.insert(r.id.clone(), stamp.clone());
        }
        state.at = Some(stamp);
        let _ = store.put_kv("cx.task_state", &state);
    }

    fn start(
        &self,
        conn: &rusqlite::Connection,
        f: &Facts,
        rules: &[TaskRule],
    ) -> Result<(), String> {
        let Some(rule) = auto::pick(rules, f).filter(|_| f.ours) else {
            return Ok(());
        };
        auto::add(
            conn,
            &Link {
                ticket: f.id.clone(),
                rule: rule.id.clone(),
                title: self.task_text(f),
                priority: raised(&rule.priority, f),
                due_at: auto::due_at(&f.created_at, rule.due_hours),
                in_app: rules.iter().any(|r| r.sends(f)),
                reply: f.reply,
                last_customer_at: f.last_customer_at.clone(),
                base_at: f.created_at.clone(),
                ..Default::default()
            },
        )
    }

    fn follow(
        &self,
        conn: &rusqlite::Connection,
        f: &Facts,
        l: &Link,
        rules: &[TaskRule],
        stamp: &str,
    ) -> Result<(), String> {
        let mut n = l.clone();
        let fits = rules.iter().any(|r| r.fits(f));
        let newer = !l.last_customer_at.is_empty() && f.last_customer_at > l.last_customer_at;
        if l.closed {
            if f.closed {
                return Ok(());
            }
            let open = match l.done_by.as_str() {
                // A person finished it: only a customer message they had not seen opens it again.
                "user" | "app" => !l.seen_at.is_empty() && f.last_customer_at > l.seen_at,
                "rule" => fits,
                // The conversation ended and is open again.
                _ => fits,
            };
            if !open {
                return Ok(());
            }
            n.closed = false;
            n.again = l.done_by != "rule";
            if n.again {
                n.base_at = f.last_customer_at.clone();
            }
        } else if (f.closed && (!l.hold || !f.ended_at.is_empty() && f.ended_at != l.hold_end))
            || (!l.hold && !fits)
        {
            let by = if f.closed { "source" } else { "rule" };
            let reason = if f.closed { "closed" } else { "unmatched" };
            return auto::set(
                conn,
                &f.id,
                &[
                    ("closed", &1),
                    ("hold", &0),
                    ("done_by", &by),
                    ("reason", &reason),
                    ("done_at", &stamp),
                    ("seen_at", &f.last_customer_at),
                    ("last_customer_at", &f.last_customer_at),
                    ("turn", &auto::turn(f.reply)),
                ],
            );
        }
        if l.hold && f.closed && !newer {
            return Ok(());
        }
        n.reply = f.reply;
        n.last_customer_at = f.last_customer_at.clone();
        n.title = self.task_text(f);
        if n.base_at.is_empty() {
            n.base_at = f.created_at.clone();
        }
        // The rule it was made with while that takes it, unless a more urgent one takes it now. The priority never goes down on its own.
        let own = rules
            .iter()
            .find(|r| r.id == l.rule && (l.hold || r.fits(f)));
        let best = auto::pick(rules, f);
        let rule = match (own, best) {
            (Some(o), Some(b)) if auto::rank(&b.priority) < auto::rank(&o.priority) => Some(b),
            (Some(o), _) => Some(o),
            (None, b) => b,
        };
        if let Some(r) = rule {
            let was = auto::rank(&l.priority);
            n.rule = r.id.clone();
            n.priority = raised(&r.priority, f);
            if r.id != l.rule && was < auto::rank(&n.priority) {
                n.rule = l.rule.clone();
                n.priority = l.priority.clone();
            } else {
                n.due_at = auto::due_at(&n.base_at, r.due_hours);
            }
        }
        n.app_on = auto::app_on(rules, f, l);
        // Deleted in the app by a person: it stays here only, until they send it again.
        n.in_app = l.in_app || n.app_on && l.app_status != "gone";
        let same = n.closed == l.closed
            && n.again == l.again
            && n.reply == l.reply
            && n.last_customer_at == l.last_customer_at
            && n.title == l.title
            && n.base_at == l.base_at
            && n.rule == l.rule
            && n.priority == l.priority
            && n.due_at == l.due_at
            && n.in_app == l.in_app
            && n.app_on == l.app_on;
        if same {
            return Ok(());
        }
        let done_by = if n.closed == l.closed {
            l.done_by.as_str()
        } else {
            ""
        };
        let done_at: Option<String> = None;
        auto::set(
            conn,
            &f.id,
            &[
                ("closed", &0),
                ("reason", &""),
                ("done_by", &done_by),
                ("done_at", &done_at),
                ("again", &(n.again as i64)),
                ("turn", &auto::turn(n.reply)),
                ("last_customer_at", &n.last_customer_at),
                ("title", &n.title),
                ("base_at", &n.base_at),
                ("rule", &n.rule),
                ("priority", &n.priority),
                ("due_at", &n.due_at),
                ("in_app", &(n.in_app as i64)),
                ("app_on", &(n.app_on as i64)),
            ],
        )
    }

    /// Drafts for tasks whose customer wrote after the last one: most urgent first, a few per pass. A draft a person
    /// changed is never touched. One message gets a few attempts when the model fails.
    fn sync_drafts(&self) {
        let Ok(_one) = self.drafting.try_lock() else {
            return;
        };
        let Ok(conn) = self.store().conn() else {
            return;
        };
        let list: Vec<String> = conn
            .prepare(
                "SELECT ticket FROM cx_task_links WHERE closed = 0 AND turn = 'reply' AND draft_edited = 0 \
AND (draft_for <> last_customer_at OR draft_tries BETWEEN 1 AND ?1) \
ORDER BY CASE priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 ELSE 2 END, last_customer_at LIMIT ?2",
            )
            .and_then(|mut st| {
                st.query_map(params![auto::DRAFT_TRIES - 1, auto::MAX_DRAFTS as i64], |r| {
                    r.get(0)
                })
                .map(|r| r.flatten().collect())
            })
            .unwrap_or_default();
        for id in list {
            if self.make_draft(&conn, &id, false).is_err() {
                // The model is not answering: the rest waits for the next pass.
                break;
            }
        }
    }

    /// Writes one draft. `force`: a person asked for a new one, so theirs is replaced.
    fn make_draft(
        &self,
        conn: &rusqlite::Connection,
        ticket: &str,
        force: bool,
    ) -> Result<(), String> {
        let store = self.store();
        let Some(l) = auto::link(conn, ticket) else {
            return Err("error.not_found".into());
        };
        let msgs = store.messages(ticket);
        // What came after the last answer; without one, everything.
        let from = msgs
            .iter()
            .rposition(|(_, m)| m.sender == "agent")
            .filter(|i| msgs[*i..].iter().any(|(_, m)| m.sender == "customer"))
            .map_or(0, |i| i + 1);
        let q = msgs[from..]
            .iter()
            .filter(|(_, m)| m.sender == "customer")
            .map(|(_, m)| m.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let summary = store
            .ai(ticket)
            .filter(|a| !a.at.is_empty())
            .and_then(|a| a.summary["ask"].as_str().map(String::from))
            .unwrap_or_default();
        let made = self.draft_reply(&q, &summary);
        let tries = if l.draft_for == l.last_customer_at && !force {
            l.draft_tries + 1
        } else {
            1
        };
        let (text, tries, res) = match made {
            Ok(d) if d.reply.is_empty() => (String::new(), 0, Ok(())),
            Ok(d) => (format!("{}{SEP}{}", d.reply, d.basis), 0, Ok(())),
            Err(e) => (String::new(), tries, Err(e)),
        };
        if force && res.is_err() {
            return Err("error.model".into());
        }
        // The person may have typed while the model was working.
        conn.execute(
            "UPDATE cx_task_links SET draft = ?1, draft_for = ?2, draft_tries = ?3, draft_edited = 0 WHERE ticket = ?4 AND (draft_edited = 0 OR ?5)",
            params![text, l.last_customer_at, tries, ticket, force],
        )
        .map_err(|e| e.to_string())?;
        res
    }

    fn domains(&self) -> HashMap<String, String> {
        let store = self.store();
        CONNECTORS
            .iter()
            .map(|k| (k.to_string(), store.connector(k).domain))
            .collect()
    }

    /// The tasks that are also in the app: made, updated, moved, and read back for what a person did there.
    fn sync_app(&self) {
        let Ok(_one) = self.tasking.try_lock() else {
            return;
        };
        let store = self.store();
        let Ok(conn) = store.conn() else { return };
        let at = now_local();
        let since = fmt(at - chrono::Duration::days(3));
        let mut list = auto::links(
            &conn,
            "l.in_app = 1 AND CASE WHEN l.task_ref = '' THEN (l.closed = 0 AND l.app_on = 1) OR l.pending = 1 \
ELSE l.closed = 0 OR l.app_status <> 'done' OR (l.done_by = 'app' AND l.done_at >= ?1) END",
            &since,
        )
        .unwrap_or_default();
        // More than one pass can read: each pass starts where the last one stopped.
        if list.len() > auto::MAX_CHECKS {
            let from = self.checked.fetch_add(auto::MAX_CHECKS, Ordering::SeqCst) % list.len();
            list.rotate_left(from);
            list.truncate(auto::MAX_CHECKS);
        }
        let mut error = None;
        if !list.is_empty() {
            let ids: Vec<String> = list.iter().map(|l| l.ticket.clone()).collect();
            let me = store.kv::<String>("cx.me");
            let facts: HashMap<String, Facts> = auto::facts(&conn, &me, at, Which::Ids(&ids))
                .unwrap_or_default()
                .into_iter()
                .map(|f| (f.id.clone(), f))
                .collect();
            let (rules, domains) = (self.task_rules().0, self.domains());
            let mut made = 0;
            for l in &list {
                let new = l.task_ref.is_empty() && !l.pending;
                if new && made >= auto::MAX_NEW {
                    continue;
                }
                made += new as usize;
                if let Err(e) = self.push(&conn, facts.get(&l.ticket), l, &rules, &domains) {
                    let key = auto::error_key(&e);
                    let _ = auto::set(&conn, &l.ticket, &[("error", &key)]);
                    error = Some(key.to_string());
                    if key == "error.task_forbidden" {
                        break;
                    }
                }
            }
        }
        let mut state: State = store.kv("cx.task_state");
        if state.error != error {
            state.error = error;
            let _ = store.put_kv("cx.task_state", &state);
        }
    }

    /// Brings one task and its copy in the app together.
    fn push(
        &self,
        conn: &rusqlite::Connection,
        f: Option<&Facts>,
        l: &Link,
        rules: &[TaskRule],
        domains: &HashMap<String, String>,
    ) -> Result<(), String> {
        let now_s = fmt(now_local());
        let mut l = l.clone();
        if l.task_ref.is_empty() {
            if l.pending {
                match self.find_task(&l.ticket) {
                    Ok(Some(found)) => {
                        auto::set(
                            conn,
                            &l.ticket,
                            &[
                                ("task_ref", &found),
                                ("pending", &0),
                                ("error", &None::<String>),
                                ("app_status", &"open"),
                                ("app_seen", &l.sent.to_string()),
                            ],
                        )?;
                        l.task_ref = found;
                        l.app_status = "open".into();
                        l.app_seen = l.sent.clone();
                    }
                    // Not in the app after a while: the capture made nothing, so ask again.
                    Ok(None)
                        if !l.closed
                            && l.app_on
                            && crate::cx::util::minutes(&l.pending_at, &now_s)
                                .is_none_or(|m| m >= 10.0) => {}
                    Ok(None) if l.closed || !l.app_on => {
                        return auto::set(conn, &l.ticket, &[("pending", &0), ("in_app", &0)]);
                    }
                    _ => return Ok(()),
                }
            }
            if l.task_ref.is_empty() {
                let Some(f) = f else { return Ok(()) };
                return self.capture(conn, f, &l, rules, domains);
            }
        }
        let item = match self.app_call("app.item", json!({ "ref": l.task_ref })) {
            Ok(v) => v["item"].clone(),
            Err(e) if missing(&e) => {
                // Deleted (or combined into another task) in the app: a person dealt with it there.
                return auto::set(
                    conn,
                    &l.ticket,
                    &[
                        ("task_ref", &""),
                        ("in_app", &0),
                        ("app_status", &"gone"),
                        ("closed", &1),
                        ("hold", &0),
                        (
                            "done_by",
                            &(if l.closed { l.done_by.as_str() } else { "app" }),
                        ),
                        ("done_at", &now_s),
                        ("seen_at", &l.last_customer_at),
                        ("error", &None::<String>),
                    ],
                );
            }
            Err(e) => return Err(e),
        };
        let done_there = matches!(item["status"].as_str(), Some("done" | "canceled"));
        if !l.closed && done_there && l.app_status == "open" {
            let done_at = item["done_at"]
                .as_str()
                .or(item["updated_at"].as_str())
                .and_then(crate::cx::util::norm)
                .unwrap_or_else(|| now_s.clone());
            if l.last_customer_at <= done_at {
                return auto::set(
                    conn,
                    &l.ticket,
                    &[
                        ("closed", &1),
                        ("hold", &0),
                        ("done_by", &"app"),
                        ("done_at", &done_at),
                        ("seen_at", &l.last_customer_at),
                        ("app_status", &"done"),
                        ("error", &None::<String>),
                    ],
                );
            }
            // The customer wrote after it was finished there.
            auto::set(conn, &l.ticket, &[("again", &1)])?;
        }
        if l.closed && !done_there && l.app_status == "done" && !item["status"].is_null() {
            // Opened again in the app.
            if f.is_some_and(|f| !f.closed) {
                auto::set(
                    conn,
                    &l.ticket,
                    &[
                        ("closed", &0),
                        ("done_by", &""),
                        ("done_at", &None::<String>),
                        ("app_status", &"open"),
                    ],
                )?;
            }
            return Ok(());
        }
        if !l.closed
            && !l.app_on
            && !done_there
            && l.app_status == "done"
            && !item["status"].is_null()
        {
            // No rule sends it any more, but a person opened it in the app: it is theirs now.
            l.app_on = true;
            auto::set(conn, &l.ticket, &[("app_on", &1), ("by_hand", &1)])?;
        }
        let open = !l.closed && l.app_on;
        if let Some(f) = f.filter(|_| open) {
            self.push_fields(conn, f, &l, &item, domains)?;
        }
        let want = if open { "open" } else { "done" };
        let there = match item["status"].as_str() {
            Some(_) if done_there => "done",
            Some(_) => "open",
            None => l.app_status.as_str(),
        };
        if there != want {
            let status = if open { "todo" } else { "done" };
            self.app_call("app.move", json!({ "ref": l.task_ref, "status": status }))?;
        }
        if l.app_status != want {
            auto::set(conn, &l.ticket, &[("app_status", &want)])?;
        }
        conn.execute(
            "UPDATE cx_task_links SET error = NULL WHERE ticket = ? AND error IS NOT NULL",
            [&l.ticket],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// Sends the fields that changed here and that nobody changed in the app. In the body only the part the plugin
    /// wrote is replaced; when that part was edited, the body is left alone.
    fn push_fields(
        &self,
        conn: &rusqlite::Connection,
        f: &Facts,
        l: &Link,
        item: &Value,
        domains: &HashMap<String, String>,
    ) -> Result<(), String> {
        let want = self.task_fields(f, l, &draft_of(l), domains);
        let diff = auto::changed(&l.sent, &want);
        if diff.is_empty() {
            return Ok(());
        }
        let mut args = serde_json::Map::new();
        for (k, v) in &diff {
            let (now, seen) = (&item[k], &l.app_seen[k]);
            if k == "body" {
                match (now.as_str(), seen.as_str()) {
                    (Some(n), Some(s)) if !s.is_empty() => {
                        if n.contains(s) {
                            let text = n.replacen(s, v.as_str().unwrap_or_default(), 1);
                            args.insert(k.clone(), json!(text));
                        }
                    }
                    _ if item.is_null() => {
                        args.insert(k.clone(), v.clone());
                    }
                    _ => {}
                }
            } else if item.is_null() || seen.is_null() || now == seen {
                args.insert(k.clone(), v.clone());
            }
        }
        let mut seen = l.app_seen.clone();
        if !args.is_empty() {
            let had_more = args.get("body").is_some_and(|b| *b != want["body"]);
            let keys: Vec<String> = args.keys().cloned().collect();
            args.insert("ref".into(), json!(l.task_ref));
            let r = self.app_call("app.update", Value::Object(args.clone()))?;
            for k in keys {
                // The app may keep a text a little differently (secrets are taken out).
                seen[&k] = if k == "body" && had_more {
                    want[&k].clone()
                } else {
                    Some(&r[&k])
                        .filter(|x| x.is_string())
                        .unwrap_or(&args[&k])
                        .clone()
                };
            }
        }
        auto::set(
            conn,
            &l.ticket,
            &[
                ("sent", &want.to_string()),
                ("due", &want["due"].as_str()),
                ("app_seen", &seen.to_string()),
            ],
        )
    }

    fn capture(
        &self,
        conn: &rusqlite::Connection,
        f: &Facts,
        l: &Link,
        rules: &[TaskRule],
        domains: &HashMap<String, String>,
    ) -> Result<(), String> {
        let want = self.task_fields(f, l, &draft_of(l), domains);
        let mut args = want.clone();
        args["tags"] = json!(["cs"]);
        let project = rules
            .iter()
            .find(|r| r.id == l.rule && !r.project.is_empty())
            .or_else(|| {
                rules
                    .iter()
                    .find(|r| r.to_app && r.fits(f) && !r.project.is_empty())
            })
            .map(|r| r.project.clone());
        if let Some(p) = project {
            args["project"] = json!(p);
        }
        // Written before the call: after a crash or a timeout the next pass looks for the task before making one.
        auto::set(
            conn,
            &l.ticket,
            &[
                ("pending", &1),
                ("pending_at", &fmt(now_local())),
                ("sent", &want.to_string()),
                ("due", &want["due"].as_str()),
            ],
        )?;
        match self.app_call("app.capture", args) {
            Ok(r) => match auto::task_ref(&r) {
                Some(task) => {
                    let mut seen = want.clone();
                    for k in ["title", "body", "priority_level", "due"] {
                        if r[k].is_string() {
                            seen[k] = r[k].clone();
                        }
                    }
                    auto::set(
                        conn,
                        &l.ticket,
                        &[
                            ("task_ref", &task),
                            ("pending", &0),
                            ("app_status", &"open"),
                            ("app_seen", &seen.to_string()),
                            ("error", &None::<String>),
                        ],
                    )
                }
                None => auto::set(conn, &l.ticket, &[("error", &"error.task_no_ref")]),
            },
            Err(e) if e.contains("timed out") => {
                auto::set(conn, &l.ticket, &[("error", &"error.task_no_ref")])
            }
            Err(e) => {
                auto::set(conn, &l.ticket, &[("pending", &0)])?;
                Err(e)
            }
        }
    }

    /// The task the app holds for this conversation key. `Err` when that could not be found out for sure.
    fn find_task(&self, ticket: &str) -> Result<Option<String>, String> {
        let k = auto::key(ticket);
        // The body of tasks in the default workspace, read directly.
        let r = self.app_call("app.tasks", json!({ "q": k, "limit": 20 }))?;
        let items = r["items"].as_array().ok_or("error.bad_response")?;
        if let Some(t) = items
            .iter()
            .find(|t| t["body"].as_str().is_some_and(|b| auto::has_key(b, &k)))
        {
            return Ok(t["ref"].as_str().map(String::from));
        }
        // Other workspaces: the search index. While it is being built, an empty answer means nothing.
        let r = self.app_call(
            "app.search",
            json!({ "q": k, "sections": ["tasks"], "limit": 5 }),
        )?;
        let hits = r["sections"]["tasks"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for h in &hits {
            let Some(task) = h["ref"].as_str() else {
                continue;
            };
            // The snippet may be cut inside the key.
            let found = h["snippet"].as_str().is_some_and(|s| auto::has_key(s, &k))
                || self.app_call("app.item", json!({ "ref": task }))?["item"]["body"]
                    .as_str()
                    .is_some_and(|b| auto::has_key(b, &k));
            if found {
                return Ok(Some(task.to_string()));
            }
        }
        if r["preparing"].as_bool() == Some(true) {
            return Err("error.task_failed".into());
        }
        Ok(None)
    }

    // ---------- the to-do screen ----------

    /// Tasks of one state: `reply`, `wait` or `done`. Urgent first, then who has waited longest; finished ones newest first.
    pub(super) fn inbox(&self, a: &Value) -> Rpc {
        let store = self.store();
        let conn = store.conn().map_err(internal)?;
        let n = |cond: &str| -> i64 {
            conn.query_row(
                &format!("SELECT count(*) FROM cx_task_links l WHERE {cond}"),
                [],
                |r| r.get(0),
            )
            .unwrap_or(0)
        };
        let (reply, wait, done) = (
            "l.closed = 0 AND l.turn <> 'wait'",
            "l.closed = 0 AND l.turn = 'wait'",
            "l.closed = 1",
        );
        let state = s(a, "state");
        let (cond, order) = match state.as_str() {
            "wait" => (wait, "l.last_customer_at"),
            "done" => (done, "l.done_at DESC"),
            _ => (
                reply,
                "CASE l.priority WHEN 'urgent' THEN 0 WHEN 'high' THEN 1 ELSE 2 END, l.last_customer_at",
            ),
        };
        let limit = a["limit"].as_i64().unwrap_or(100).clamp(1, 500);
        let rows = self
            .inbox_rows(&conn, &format!("{cond} ORDER BY {order} LIMIT {limit}"), "")
            .map_err(internal)?;
        let connectors: Vec<Value> = CONNECTORS
            .iter()
            .map(|k| store.connector(k))
            .filter(|c| c.enabled)
            .map(|c| json!({ "kind": c.kind, "status": c.status, "error": c.error, "synced_at": c.synced_at }))
            .collect();
        let task_state: State = store.kv("cx.task_state");
        Ok(
            json!({ "rows": rows, "counts": { "reply": n(reply), "wait": n(wait), "done": n(done) }, "connectors": connectors,
            "tickets": store.ticket_count(), "error": task_state.error, "ai": self.ai_view() }),
        )
    }

    fn inbox_rows(
        &self,
        conn: &rusqlite::Connection,
        tail: &str,
        arg: &str,
    ) -> Result<Vec<Value>, String> {
        let names: HashMap<String, String> = self
            .task_rules()
            .0
            .into_iter()
            .map(|r| (r.id, r.name))
            .collect();
        let now_s = fmt(now_local());
        let sql = format!(
            "SELECT l.ticket, l.rule, l.title, l.closed, l.turn, l.priority, l.due_at, l.last_customer_at, l.done_at, l.done_by, l.again, \
l.in_app, l.task_ref, l.pending, l.error, coalesce(t.channel, ''), coalesce(t.source, ''), t.customer_name, coalesce(a.angry, 0), coalesce(a.q_type, ''), \
coalesce(p.name, ''), coalesce(t.body, '') <> '', coalesce(x.tries, 0) >= {}, coalesce(t.close_eff IS NOT NULL, 1), l.app_on \
FROM cx_task_links l LEFT JOIN cx_tickets t ON t.id = l.ticket LEFT JOIN cx_ai a ON a.ticket = l.ticket \
LEFT JOIN cx_accounts acc ON acc.id = t.agent_account LEFT JOIN cx_people p ON p.id = acc.person \
LEFT JOIN cx_ai_tries x ON x.ticket = l.ticket WHERE ?1 = ?1 AND {tail}",
            crate::cx::store::AI_TRIES
        );
        let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = st
            .query_map([arg], |r| {
                let rule: String = r.get(1)?;
                let closed = r.get::<_, i64>(3)? == 1;
                let due_at: Option<String> = r.get(6)?;
                let task_ref: String = r.get(12)?;
                let in_app = r.get::<_, i64>(11)? == 1;
                let state = if closed {
                    "done".to_string()
                } else {
                    r.get::<_, String>(4)?
                };
                let app = if !task_ref.is_empty() {
                    "made"
                } else if r.get::<_, i64>(13)? == 1 {
                    "pending"
                } else if in_app && r.get::<_, i64>(24)? == 1 {
                    "waiting"
                } else {
                    ""
                };
                Ok(json!({ "ticket": r.get::<_, String>(0)?, "rule": rule, "rule_name": names.get(&rule), "title": r.get::<_, String>(2)?,
                    "state": state, "priority": r.get::<_, String>(5)?, "late": !closed && due_at.as_deref().is_some_and(|d| d < now_s.as_str()),
                    "due_at": due_at, "last_at": r.get::<_, String>(7)?, "done_at": r.get::<_, Option<String>>(8)?, "done_by": r.get::<_, String>(9)?,
                    "again": r.get::<_, i64>(10)? == 1, "app": app, "ref": task_ref, "error": r.get::<_, Option<String>>(14)?,
                    "channel": r.get::<_, String>(15)?, "source": r.get::<_, String>(16)?, "customer": r.get::<_, Option<String>>(17)?,
                    "angry": r.get::<_, i64>(18)? == 1, "type": r.get::<_, String>(19)?, "agent": r.get::<_, String>(20)?,
                    "readable": r.get::<_, bool>(21)?, "ai_failed": r.get::<_, bool>(22)?, "ended": r.get::<_, bool>(23)? }))
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    /// One task with its conversation, draft and memo.
    pub(super) fn inbox_task(&self, ticket: &str) -> Rpc {
        let store = self.store();
        let conn = store.conn().map_err(internal)?;
        let mut row = self
            .inbox_rows(&conn, "l.ticket = ?1", ticket)
            .map_err(internal)?
            .pop()
            .ok_or(user("error.not_found"))?;
        let l = auto::link(&conn, ticket).ok_or(user("error.not_found"))?;
        let d = draft_of(&l);
        row["draft"] = json!({ "text": d.reply, "basis": d.basis, "edited": l.draft_edited,
            "pending": !l.closed && l.reply && !l.draft_edited && l.draft_for != l.last_customer_at,
            "failed": l.draft_tries > 0, "old": l.draft_edited && l.draft_for != l.last_customer_at });
        row["memo"] = json!(l.memo);
        row["hold"] = json!(l.hold);
        row["messages"] = json!(
            store
                .messages(ticket)
                .into_iter()
                .map(|(n, m)| json!({ "seq": n, "at": m.at, "sender": m.sender, "text": m.text }))
                .collect::<Vec<_>>()
        );
        row["url"] = json!(
            auto::facts(&conn, "", now_local(), Which::Ids(&[ticket.to_string()]))
                .unwrap_or_default()
                .first()
                .and_then(|f| {
                    let d = self.domains();
                    self.origin_url(f, d.get(&f.source).map(String::as_str).unwrap_or_default())
                })
        );
        row["types"] = json!(store.types().q_type);
        Ok(row)
    }

    /// The memo and the draft as a person leaves them. An emptied draft is theirs too.
    pub(super) fn save_task(&self, a: &Value) -> Rpc {
        let id = s(a, "ticket");
        let conn = self.store().conn().map_err(internal)?;
        let l = auto::link(&conn, &id).ok_or(user("error.not_found"))?;
        if let Some(m) = a["memo"].as_str() {
            auto::set(&conn, &id, &[("memo", &clip_raw(m, 5000))]).map_err(internal)?;
        }
        if let Some(d) = a["draft"].as_str()
            && d != draft_of(&l).reply
        {
            let text = format!("{}{SEP}{}", clip_raw(d, 5000), draft_of(&l).basis);
            auto::set(
                &conn,
                &id,
                &[
                    ("draft", &text),
                    ("draft_edited", &1),
                    ("draft_for", &l.last_customer_at),
                    ("draft_tries", &0),
                ],
            )
            .map_err(internal)?;
        }
        Ok(json!({ "ok": true }))
    }

    /// `done`, `reopen`, `send` (to the app), `draft` (a new one) or `classify` for one task.
    pub(super) fn task_action(&self, a: &Value) -> Rpc {
        let id = s(a, "ticket");
        let store = self.store();
        let conn = store.conn().map_err(internal)?;
        let l = auto::link(&conn, &id).ok_or(user("error.not_found"))?;
        match s(a, "action").as_str() {
            "done" => {
                // A message that arrived after the screen was drawn was not seen: it opens the task again.
                let seen = opt(a, "seen")
                    .filter(|x| *x < l.last_customer_at)
                    .unwrap_or_else(|| l.last_customer_at.clone());
                auto::set(
                    &conn,
                    &id,
                    &[
                        ("closed", &1),
                        ("hold", &0),
                        ("done_by", &"user"),
                        ("reason", &""),
                        ("done_at", &fmt(now_local())),
                        ("seen_at", &seen),
                    ],
                )
                .map_err(internal)?;
                self.sync_app();
            }
            "reopen" => {
                let end = auto::facts(
                    &conn,
                    "",
                    now_local(),
                    Which::Ids(std::slice::from_ref(&id)),
                )
                .unwrap_or_default()
                .pop()
                .map_or_else(String::new, |f| f.ended_at);
                auto::set(
                    &conn,
                    &id,
                    &[
                        ("closed", &0),
                        ("hold", &1),
                        ("hold_end", &end),
                        ("done_by", &""),
                        ("reason", &""),
                        ("done_at", &None::<String>),
                    ],
                )
                .map_err(internal)?;
                self.sync_app();
            }
            "send" => {
                auto::set(
                    &conn,
                    &id,
                    &[
                        ("in_app", &1),
                        ("app_on", &1),
                        ("by_hand", &1),
                        (
                            "app_status",
                            &(if l.app_status == "gone" {
                                ""
                            } else {
                                l.app_status.as_str()
                            }),
                        ),
                    ],
                )
                .map_err(internal)?;
                self.sync_app();
                // A refused or failed call is this button's answer, not only a line in the list.
                if let Some(e) = self
                    .inbox_rows(&conn, "l.ticket = ?1", &id)
                    .map_err(internal)?
                    .first()
                    .and_then(|r| r["error"].as_str().map(String::from))
                    .filter(|e| e != "error.task_no_ref")
                {
                    return Err(user(e));
                }
            }
            "draft" => self.make_draft(&conn, &id, true).map_err(internal)?,
            "classify" => self.classify_one(&id).map_err(internal)?,
            _ => return Err(user("error.bad_field")),
        }
        self.inbox_task(&id)
    }
}

fn draft_of(l: &Link) -> Draft {
    let (reply, basis) = l.draft.split_once(SEP).unwrap_or((&l.draft, ""));
    Draft {
        reply: reply.to_string(),
        basis: basis.to_string(),
    }
}

/// An angry customer raises the priority to at least high.
fn raised(priority: &str, f: &Facts) -> String {
    if f.angry && auto::rank(priority) > auto::rank("high") {
        "high".into()
    } else {
        priority.into()
    }
}

/// Cuts a text a person typed without touching its lines.
fn clip_raw(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
