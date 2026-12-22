//! Tasks the app gets from conversations: the rules, the list and the pass that sends them (see `cx::tasks`).
use super::*;
use crate::cx::tasks::{Facts, Save, State};
use crate::cx::util::{fmt, mask_text};
use rusqlite::params;

/// How a draft and its basis are kept in one column.
const SEP: char = '\u{1f}';

const DRAFT_SYSTEM: &str = "You draft a reply an agent can send to a customer. Use only the passages given: they are \
the team's FAQ and reply scripts. Write in the customer's language, in two to five short sentences, polite and concrete. \
Answer the customer's actual question. When no passage answers that exact question, set found to false and leave reply empty. \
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

impl App {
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
        self.store()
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
            "SELECT l.ticket, l.rule, l.task_ref, l.title, l.closed, l.due_at, l.priority, l.created_at, l.updated_at, l.error, l.draft <> '', \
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

    /// A reply drafted from the FAQ and scripts in the documents section, with the document it rests on.
    /// Empty without a passage, or when the passage the model used does not hold what the customer asks about.
    pub(super) fn draft_reply(&self, f: &Facts) -> Draft {
        let q = [&f.customer_text, &f.first_text, &f.subject]
            .into_iter()
            .find(|x| !x.trim().is_empty())
            .cloned()
            .unwrap_or_default();
        if q.trim().is_empty() {
            return Draft::default();
        }
        let hits = self.docs_search(&q);
        let passages: Vec<Value> = hits
            .iter()
            .enumerate()
            .map(|(i, h)| json!({ "n": i + 1, "source": h["source"], "text": clip(h["text"].as_str().unwrap_or_default(), 800) }))
            .collect();
        if passages.is_empty() {
            return Draft::default();
        }
        let input =
            json!({ "question": clip(&q, 800), "summary": f.summary, "passages": passages });
        let Ok(v) = self.model_json(DRAFT_SYSTEM, &input, &draft_schema()) else {
            return Draft::default();
        };
        let used = v["used"].as_u64().unwrap_or(1).max(1) as usize - 1;
        let Some(hit) = hits.get(used) else {
            return Draft::default();
        };
        let reply = clip(v["reply"].as_str().unwrap_or_default().trim(), 1200);
        if !v["found"].as_bool().unwrap_or(false)
            || reply.is_empty()
            || !auto::covers(&q, hit["text"].as_str().unwrap_or_default())
        {
            return Draft::default();
        }
        let mut basis = hit["source"].as_str().unwrap_or_default().to_string();
        if let Some(loc) = hit["loc"].as_str().filter(|l| !l.is_empty()) {
            basis = format!("{basis} {loc}");
        }
        Draft { reply, basis }
    }

    fn task_fields(
        &self,
        f: &Facts,
        rule: &TaskRule,
        draft: &Draft,
        domains: &HashMap<String, String>,
    ) -> (Value, Option<String>) {
        let channel = self.t(&format!("channel.{}", f.channel), &[]);
        let text = if f.first_text.is_empty() {
            f.subject.clone()
        } else {
            f.first_text.clone()
        };
        let head = if f.q_type.is_empty() {
            channel.clone()
        } else {
            f.q_type.clone()
        };
        let title = self.t(
            "task.title",
            &[
                ("type", head),
                (
                    "text",
                    clip(&mask_text(text.lines().next().unwrap_or_default()), 60),
                ),
            ],
        );
        let due_at = auto::due_at(&f.created_at, rule.due_hours);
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
        if let Some(u) = auto::source_url(&f.source, &f.ext_id, domain) {
            body.push(self.t("task.link", &[("url", u)]));
        }
        body.push(self.t("task.key", &[("key", auto::key(&f.id))]));
        let mut v =
            json!({ "title": title, "body": body.join("\n"), "priority_level": rule.priority });
        if let Some(d) = &due_at {
            v["due"] = json!(d.get(..10).unwrap_or(d));
        }
        (v, due_at)
    }

    /// One pass: new matches become tasks, changed ones are updated, ones no rule takes any more (or whose
    /// conversation ended) are done, and ones that match again open again. A refused scope stops the pass and is
    /// shown as the state; syncs keep running.
    pub fn sync_tasks(&self) {
        let Ok(_one) = self.tasking.try_lock() else {
            return;
        };
        let store = self.store();
        let Ok(conn) = store.conn() else { return };
        let at = now_local();
        let (rules, _) = self.task_rules();
        let me = store.kv::<String>("cx.me");
        let Ok(facts) = auto::facts(&conn, &me, at, !store.types().is_empty()) else {
            return;
        };
        let domains: HashMap<String, String> = CONNECTORS
            .iter()
            .map(|k| (k.to_string(), store.connector(k).domain))
            .collect();
        let mut state: State = store.kv("cx.task_state");
        state.error = None;
        let stamp = fmt(at);
        for r in rules.iter().filter(|r| r.enabled) {
            state.rules.insert(r.id.clone(), stamp.clone());
        }
        let mut made = 0;
        for f in facts {
            let res = match auto::link(&conn, &f.id) {
                None => {
                    if made >= auto::MAX_NEW || !f.ready {
                        continue;
                    }
                    let Some(rule) = rules.iter().find(|r| r.matches(&f)) else {
                        continue;
                    };
                    made += 1;
                    self.make_task(&conn, &f, rule, &domains)
                }
                Some(l) => self.follow_task(&conn, &f, &l, &rules, &domains),
            };
            if let Err(e) = res {
                state.error = Some(auto::error_key(&e).to_string());
                if auto::error_key(&e) == "error.task_forbidden" {
                    break;
                }
            }
        }
        state.at = Some(stamp);
        let _ = store.put_kv("cx.task_state", &state);
    }

    fn make_task(
        &self,
        conn: &rusqlite::Connection,
        f: &Facts,
        rule: &TaskRule,
        domains: &HashMap<String, String>,
    ) -> Result<(), String> {
        let draft = self.draft_reply(f);
        let (want, due_at) = self.task_fields(f, rule, &draft, domains);
        let mut args = want.clone();
        args["tags"] = json!(["cs"]);
        if !rule.project.is_empty() {
            args["project"] = json!(rule.project);
        }
        let kept = if draft.reply.is_empty() {
            String::new()
        } else {
            format!("{}{SEP}{}", draft.reply, draft.basis)
        };
        let mut save = Save {
            rule: &rule.id,
            task_ref: "",
            sent: &want,
            draft: Some(&kept),
            due_at: due_at.as_deref(),
            ..Default::default()
        };
        match self.app_call("app.capture", args) {
            Ok(r) => match auto::task_ref(&r) {
                Some(task) => auto::put_link(
                    conn,
                    &f.id,
                    &Save {
                        task_ref: &task,
                        ..save
                    },
                ),
                None => {
                    // The app made something but did not say what: find it by its key next time, never make another.
                    save.pending = true;
                    save.error = Some("error.task_no_ref");
                    auto::put_link(conn, &f.id, &save)
                }
            },
            Err(e) => {
                // A timeout may still have made the task. A refusal did not.
                let timed_out = e.contains("timed out");
                save.pending = timed_out;
                save.error = Some(if timed_out {
                    "error.task_no_ref"
                } else {
                    auto::error_key(&e)
                });
                let _ = auto::put_link(conn, &f.id, &save);
                Err(e)
            }
        }
    }

    /// The task the app holds for this conversation key, if a search finds it. `Err` when the search failed.
    fn find_task(&self, ticket: &str) -> Result<Option<String>, String> {
        let k = auto::key(ticket);
        let r = self.app_call(
            "app.search",
            json!({ "q": k, "sections": ["tasks"], "limit": 5 }),
        )?;
        let mut lists: Vec<&Value> = vec![];
        if let Some(o) = r.as_object() {
            lists.extend(o.values().filter(|v| v.is_array()));
        }
        if r.is_array() {
            lists.push(&r);
        }
        Ok(lists
            .into_iter()
            .flat_map(|l| l.as_array().into_iter().flatten())
            .find(|h| {
                [&h["snippet"], &h["title"], &h["body"]]
                    .iter()
                    .any(|x| x.as_str().is_some_and(|s| s.contains(&k)))
            })
            .and_then(|h| h["ref"].as_str().map(String::from)))
    }

    fn follow_task(
        &self,
        conn: &rusqlite::Connection,
        f: &Facts,
        l: &auto::Link,
        rules: &[TaskRule],
        domains: &HashMap<String, String>,
    ) -> Result<(), String> {
        let mut l = l.clone();
        if l.task_ref.is_empty() {
            if l.pending {
                match self.find_task(&f.id) {
                    Ok(Some(found)) => l.task_ref = found,
                    // Not in the app after a while: the capture made nothing, so make it again.
                    Ok(None)
                        if crate::cx::util::minutes(&l.created_at, &fmt(now_local()))
                            .is_some_and(|m| m >= 10.0) =>
                    {
                        let _ = conn.execute("DELETE FROM cx_task_links WHERE ticket = ?", [&f.id]);
                        return self.retry(conn, f, rules, domains);
                    }
                    _ => return Ok(()),
                }
            } else {
                // The capture was refused last time: try again while the conversation still matches.
                let _ = conn.execute("DELETE FROM cx_task_links WHERE ticket = ?", [&f.id]);
                return self.retry(conn, f, rules, domains);
            }
        }
        let now_rule = rules.iter().find(|r| r.matches(f));
        let rule = rules
            .iter()
            .find(|r| r.id == l.rule)
            .or(now_rule)
            .cloned()
            .unwrap_or_else(|| TaskRule {
                id: l.rule.clone(),
                priority: l.sent["priority_level"].as_str().unwrap_or("medium").into(),
                ..Default::default()
            });
        let (reply, basis) = l.draft.split_once(SEP).unwrap_or((&l.draft, ""));
        let draft = Draft {
            reply: reply.to_string(),
            basis: basis.to_string(),
        };
        let (mut want, due_at) = self.task_fields(f, &rule, &draft, domains);
        // The priority goes up for an angry customer and never down on its own.
        if f.angry && rule.priority != "urgent" && l.sent["priority_level"] != json!("urgent") {
            want["priority_level"] = json!("high");
        }
        let diff = auto::changed(&l.sent, &want);
        let mut sent = l.sent.clone();
        let open = now_rule.is_some();
        let reason = if f.closed {
            "closed"
        } else if !open {
            "unmatched"
        } else {
            ""
        };
        let save = |sent: &Value, closed: bool, error: Option<&str>| {
            auto::put_link(
                conn,
                &f.id,
                &Save {
                    rule: &l.rule,
                    task_ref: &l.task_ref,
                    sent,
                    draft: None,
                    closed,
                    reason,
                    pending: false,
                    due_at: due_at.as_deref(),
                    error,
                },
            )
        };
        if !diff.is_empty() {
            let mut args = Value::Object(diff.clone());
            args["ref"] = json!(l.task_ref);
            if let Err(e) = self.app_call("app.update", args) {
                let _ = save(&sent, l.closed, Some(auto::error_key(&e)));
                return Err(e);
            }
            for (k, v) in diff {
                sent[k] = v;
            }
        }
        if open == l.closed {
            let status = if open { "todo" } else { "done" };
            if let Err(e) =
                self.app_call("app.move", json!({ "ref": l.task_ref, "status": status }))
            {
                let _ = save(&sent, l.closed, Some(auto::error_key(&e)));
                return Err(e);
            }
        }
        save(&sent, !open, None)
    }

    fn retry(
        &self,
        conn: &rusqlite::Connection,
        f: &Facts,
        rules: &[TaskRule],
        domains: &HashMap<String, String>,
    ) -> Result<(), String> {
        match rules.iter().find(|r| r.matches(f)) {
            Some(rule) if f.ready => self.make_task(conn, f, rule, domains),
            _ => Ok(()),
        }
    }
}
