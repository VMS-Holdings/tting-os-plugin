//! SQL of the CX tables. Every write of a conversation goes through `upsert`, which stores its derived values.
use crate::cx::metrics::derive;
use crate::cx::model::*;
use crate::util::{new_id, now};
use chrono::NaiveDateTime;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
    pub db: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct Ai {
    pub q_type: Option<String>,
    pub service_type: Option<String>,
    pub customer_type: Option<String>,
    pub angry: Option<bool>,
    pub sent_in: Option<String>,
    pub sent_out: Option<String>,
    pub summary: Value,
    pub keywords: Vec<String>,
    /// Fields a person set: a new run keeps them.
    pub fixed: Vec<String>,
    pub at: String,
    pub error: Option<String>,
}

pub const AI_FIELDS: [&str; 7] = [
    "q_type",
    "service_type",
    "customer_type",
    "angry",
    "sent_in",
    "sent_out",
    "summary",
];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    pub new: i64,
    pub updated: i64,
}

/// Model attempts one conversation gets before it is left for a person.
pub const AI_TRIES: i64 = 3;
/// Conversations a change of the type lists sends back to the model at most.
pub const REQUEUE_MAX: i64 = 500;

/// A conversation is a repeat when it was reopened or the same customer wrote within the 7 days before.
const RECONTACT: &str = "CASE WHEN reopens > 0 OR (customer_key <> '' AND inbound = 1 AND EXISTS (
  SELECT 1 FROM cx_tickets p WHERE p.customer_key = cx_tickets.customer_key AND p.id <> cx_tickets.id AND p.inbound = 1
  AND p.created_at < cx_tickets.created_at AND p.created_at >= strftime('%Y-%m-%dT%H:%M:%S', cx_tickets.created_at, '-7 days'))) THEN 1 ELSE 0 END";

impl Store {
    pub fn new(root: &Path, db: &Path) -> Self {
        Store {
            root: root.to_path_buf(),
            db: db.to_path_buf(),
        }
    }

    pub fn conn(&self) -> Result<Connection, String> {
        crate::db::open(&self.db)
    }

    // ---------- kv ----------

    pub fn kv<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        self.conn()
            .ok()
            .and_then(|c| {
                c.query_row("SELECT value FROM kv WHERE key = ?", [key], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .ok()
                .flatten()
            })
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn put_kv<T: Serialize>(&self, key: &str, v: &T) -> Result<(), String> {
        let s = serde_json::to_string(v).map_err(err)?;
        self.conn()?
            .execute(
                "INSERT INTO kv (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, s],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn settings(&self) -> Settings {
        let mut s: Settings = self.kv("cx.settings");
        s.clean();
        s
    }

    /// Settings with each account's working minutes looked up, for `derive`.
    fn derive_settings(&self, conn: &Connection) -> Settings {
        let mut s = self.settings();
        if s.person_minutes.is_empty() {
            return s;
        }
        if let Ok(mut st) = conn.prepare("SELECT id, person FROM cx_accounts WHERE person <> ''")
            && let Ok(rows) =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            for (id, person) in rows.flatten() {
                if let Some(v) = s.person_minutes.get(&person) {
                    s.account_minutes.insert(id, *v);
                }
            }
        }
        s
    }

    pub fn types(&self) -> Types {
        self.kv("cx.types")
    }

    pub fn qa_criteria(&self) -> QaCriteria {
        self.kv("cx.qa")
    }

    // ---------- conversations ----------

    /// Inserts or replaces conversations with their messages; a conversation whose `updated_at` is not newer
    /// than the stored one is left alone. Messages are replaced only when some are given.
    pub fn upsert(
        &self,
        batch: &[(Ticket, Vec<Message>)],
        at: NaiveDateTime,
    ) -> Result<Saved, String> {
        let mut conn = self.conn()?;
        let s = self.derive_settings(&conn);
        let mut touched: Vec<(String, String)> = vec![];
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        let mut saved = Saved::default();
        for (t, msgs) in batch {
            let id = t.id();
            let old: Option<String> = tx
                .query_row(
                    "SELECT updated_at FROM cx_tickets WHERE id = ?",
                    [&id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(err)?;
            if let Some(o) = &old
                && o.as_str() >= t.updated_at.as_str()
            {
                continue;
            }
            let d = derive(t, &s, at);
            tx.execute(
                "INSERT INTO cx_tickets (id, source, ext_id, channel, status, tags, customer_key, customer_name, customer_email, \
customer_phone, first_speaker, start_agent, end_agent, created_at, updated_at, first_response_at, resolved_at, closed_at, \
last_message_at, reopens, work_min, csat, csat_comment, subject, body, product, inbound, answered, frt_min, handle_min, \
resolve_min, close_eff, sla_met, cost, agent_account, url) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, \
?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36) \
ON CONFLICT(id) DO UPDATE SET channel = excluded.channel, status = excluded.status, tags = excluded.tags, \
customer_key = excluded.customer_key, customer_name = excluded.customer_name, customer_email = excluded.customer_email, \
customer_phone = excluded.customer_phone, first_speaker = excluded.first_speaker, start_agent = excluded.start_agent, \
end_agent = excluded.end_agent, created_at = excluded.created_at, updated_at = excluded.updated_at, \
first_response_at = excluded.first_response_at, resolved_at = excluded.resolved_at, closed_at = excluded.closed_at, \
last_message_at = excluded.last_message_at, reopens = excluded.reopens, work_min = excluded.work_min, csat = excluded.csat, \
csat_comment = excluded.csat_comment, subject = excluded.subject, body = excluded.body, product = excluded.product, \
inbound = excluded.inbound, answered = excluded.answered, frt_min = excluded.frt_min, handle_min = excluded.handle_min, \
resolve_min = excluded.resolve_min, close_eff = excluded.close_eff, sla_met = excluded.sla_met, cost = excluded.cost, \
agent_account = excluded.agent_account, url = excluded.url",
                params![
                    id, t.source, t.ext_id, t.channel, t.status, json!(t.tags).to_string(), t.customer_key,
                    t.customer_name, t.customer_email, t.customer_phone, t.first_speaker, t.start_agent, t.end_agent,
                    t.created_at, t.updated_at, t.first_response_at, t.resolved_at, t.closed_at, t.last_message_at,
                    t.reopens, t.work_min, t.csat, t.csat_comment, t.subject, t.body, t.product, d.inbound as i64,
                    d.answered as i64, d.frt_min, d.handle_min, d.resolve_min, d.close_eff, d.sla_met.map(|b| b as i64),
                    d.cost, d.agent_account, t.url
                ],
            )
            .map_err(err)?;
            touched.push((id.clone(), t.customer_key.clone()));
            if !msgs.is_empty() {
                tx.execute("DELETE FROM cx_messages WHERE ticket = ?", [&id])
                    .map_err(err)?;
                for (i, m) in msgs.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO cx_messages (ticket, seq, at, sender, account, text) VALUES (?, ?, ?, ?, ?, ?)",
                        params![id, i as i64 + 1, m.at, m.sender, m.account, m.text],
                    )
                    .map_err(err)?;
                }
            }
            if old.is_some() {
                saved.updated += 1;
                // A changed conversation is read again by the model, except the fields a person fixed.
                tx.execute("UPDATE cx_ai SET at = '' WHERE ticket = ?", [&id])
                    .map_err(err)?;
                tx.execute("DELETE FROM cx_ai_tries WHERE ticket = ?", [&id])
                    .map_err(err)?;
            } else {
                saved.new += 1;
            }
        }
        for (id, customer) in &touched {
            // Only this customer's conversations can change: the whole table took seconds on a long history.
            tx.execute(
                &format!("UPDATE cx_tickets SET recontact = {RECONTACT} WHERE id = ?"),
                [id],
            )
            .map_err(err)?;
            if !customer.is_empty() {
                tx.execute(
                    &format!(
                        "UPDATE cx_tickets SET recontact = {RECONTACT} WHERE customer_key = ?"
                    ),
                    [customer],
                )
                .map_err(err)?;
            }
        }
        tx.commit().map_err(err)?;
        Ok(saved)
    }

    pub fn delete_tickets(&self, ids: &[String]) -> Result<(), String> {
        let conn = self.conn()?;
        for id in ids {
            for sql in [
                "DELETE FROM cx_tickets WHERE id = ?",
                "DELETE FROM cx_messages WHERE ticket = ?",
                "DELETE FROM cx_ai WHERE ticket = ?",
                "DELETE FROM cx_qa WHERE ticket = ?",
                "DELETE FROM cx_ai_tries WHERE ticket = ?",
            ] {
                conn.execute(sql, [id]).map_err(err)?;
            }
            conn.execute(
                "UPDATE cx_task_links SET closed = 1, done_by = 'source', reason = 'closed', done_at = ?2 WHERE ticket = ?1 AND closed = 0",
                params![id, crate::cx::util::fmt(crate::cx::util::now_local())],
            )
            .map_err(err)?;
        }
        Ok(())
    }

    /// The conversations a scan listed, changed or not.
    pub fn mark_seen(&self, source: &str, ext_ids: &[String], at: &str) -> Result<(), String> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        for id in ext_ids {
            tx.execute(
                "UPDATE cx_tickets SET seen_at = ? WHERE id = ?",
                params![at, format!("{source}:{id}")],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)
    }

    /// Open conversations of `source` no scan since `at` has listed.
    pub fn unseen_open(&self, source: &str, at: &str, limit: usize) -> Vec<String> {
        let Ok(conn) = self.conn() else { return vec![] };
        conn.prepare(
            "SELECT ext_id FROM cx_tickets WHERE source = ? AND close_eff IS NULL AND seen_at < ? ORDER BY created_at DESC LIMIT ?",
        )
        .and_then(|mut st| {
            st.query_map(params![source, at, limit as i64], |r| r.get(0))
                .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default()
    }

    pub fn updated_at(&self, ticket: &str) -> Option<String> {
        self.conn()
            .ok()?
            .query_row(
                "SELECT updated_at FROM cx_tickets WHERE id = ?",
                [ticket],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Conversations the source no longer lists as open and has no details of: closed when that was noticed.
    pub fn end_tickets(
        &self,
        source: &str,
        ext_ids: &[String],
        at: NaiveDateTime,
    ) -> Result<(), String> {
        if ext_ids.is_empty() {
            return Ok(());
        }
        let conn = self.conn()?;
        let at_s = crate::cx::util::fmt(at);
        for id in ext_ids {
            conn.execute(
                "UPDATE cx_tickets SET status = 'closed', closed_at = coalesce(last_message_at, ?1) \
WHERE id = ?2 AND close_eff IS NULL",
                params![at_s, format!("{source}:{id}")],
            )
            .map_err(err)?;
        }
        self.rederive(at, true).map(|_| ())
    }

    /// Derived values again, after a setting they use changed or time closed open conversations.
    pub fn rederive(&self, at: NaiveDateTime, only_open: bool) -> Result<usize, String> {
        let mut conn = self.conn()?;
        let s = self.derive_settings(&conn);
        let list = {
            let sql = format!(
                "SELECT id, source, ext_id, channel, first_speaker, start_agent, end_agent, created_at, first_response_at, \
resolved_at, closed_at, last_message_at, work_min FROM cx_tickets{}",
                if only_open {
                    " WHERE close_eff IS NULL"
                } else {
                    ""
                }
            );
            let mut st = conn.prepare(&sql).map_err(err)?;
            let rows = st
                .query_map([], |r| {
                    Ok(Ticket {
                        source: r.get(1)?,
                        ext_id: r.get(2)?,
                        channel: r.get(3)?,
                        first_speaker: r.get(4)?,
                        start_agent: r.get(5)?,
                        end_agent: r.get(6)?,
                        created_at: r.get(7)?,
                        first_response_at: r.get(8)?,
                        resolved_at: r.get(9)?,
                        closed_at: r.get(10)?,
                        last_message_at: r.get(11)?,
                        work_min: r.get(12)?,
                        ..Default::default()
                    })
                })
                .map_err(err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(err)?
        };
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        for t in &list {
            let d = derive(t, &s, at);
            tx.execute(
                "UPDATE cx_tickets SET inbound = ?, answered = ?, frt_min = ?, handle_min = ?, resolve_min = ?, close_eff = ?, \
sla_met = ?, cost = ?, agent_account = ? WHERE id = ?",
                params![
                    d.inbound as i64, d.answered as i64, d.frt_min, d.handle_min, d.resolve_min, d.close_eff,
                    d.sla_met.map(|b| b as i64), d.cost, d.agent_account, t.id()
                ],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        Ok(list.len())
    }

    pub fn ticket_count(&self) -> i64 {
        self.conn()
            .and_then(|c| {
                c.query_row("SELECT count(*) FROM cx_tickets", [], |r| r.get(0))
                    .map_err(err)
            })
            .unwrap_or(0)
    }

    pub fn count_by_source(&self, source: &str) -> i64 {
        self.conn()
            .and_then(|c| {
                c.query_row(
                    "SELECT count(*) FROM cx_tickets WHERE source = ?",
                    [source],
                    |r| r.get(0),
                )
                .map_err(err)
            })
            .unwrap_or(0)
    }

    pub fn messages(&self, ticket: &str) -> Vec<(i64, Message)> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut st) = conn.prepare(
            "SELECT seq, at, sender, account, text FROM cx_messages WHERE ticket = ? ORDER BY seq",
        ) else {
            return vec![];
        };
        st.query_map([ticket], |r| {
            Ok((
                r.get(0)?,
                Message {
                    at: r.get(1)?,
                    sender: r.get(2)?,
                    account: r.get(3)?,
                    text: r.get(4)?,
                },
            ))
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    // ---------- AI properties ----------

    pub fn ai(&self, ticket: &str) -> Option<Ai> {
        let conn = self.conn().ok()?;
        conn.query_row(
            "SELECT q_type, service_type, customer_type, angry, sent_in, sent_out, summary, keywords, fixed, at, error FROM cx_ai WHERE ticket = ?",
            [ticket],
            |r| {
                Ok(Ai {
                    q_type: r.get(0)?,
                    service_type: r.get(1)?,
                    customer_type: r.get(2)?,
                    angry: r.get::<_, Option<i64>>(3)?.map(|v| v == 1),
                    sent_in: r.get(4)?,
                    sent_out: r.get(5)?,
                    summary: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or(Value::Null),
                    keywords: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                    fixed: serde_json::from_str::<Vec<String>>(&r.get::<_, String>(8)?).unwrap_or_default(),
                    at: r.get(9)?,
                    error: r.get(10)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Saves model values; fields a person fixed keep their value.
    pub fn save_ai(&self, ticket: &str, new: &Ai) -> Result<(), String> {
        let old = self.ai(ticket);
        let mut v = new.clone();
        if let Some(o) = &old {
            v.fixed = o.fixed.clone();
            for f in &o.fixed {
                match f.as_str() {
                    "q_type" => v.q_type = o.q_type.clone(),
                    "service_type" => v.service_type = o.service_type.clone(),
                    "customer_type" => v.customer_type = o.customer_type.clone(),
                    "angry" => v.angry = o.angry,
                    "sent_in" => v.sent_in = o.sent_in.clone(),
                    "sent_out" => v.sent_out = o.sent_out.clone(),
                    "summary" => v.summary = o.summary.clone(),
                    _ => {}
                }
            }
        }
        self.write_ai(ticket, &v)
    }

    pub fn write_ai(&self, ticket: &str, v: &Ai) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO cx_ai (ticket, q_type, service_type, customer_type, angry, sent_in, sent_out, summary, keywords, fixed, at, error)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(ticket) DO UPDATE SET q_type = excluded.q_type, service_type = excluded.service_type,
customer_type = excluded.customer_type, angry = excluded.angry, sent_in = excluded.sent_in, sent_out = excluded.sent_out,
summary = excluded.summary, keywords = excluded.keywords, fixed = excluded.fixed, at = excluded.at, error = excluded.error",
                params![
                    ticket, v.q_type, v.service_type, v.customer_type, v.angry.map(|b| b as i64), v.sent_in, v.sent_out,
                    v.summary.to_string(), json!(v.keywords).to_string(), json!(v.fixed).to_string(), v.at, v.error
                ],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Conversations the model has not read yet (or read before they changed): open ones first, then the newest.
    /// One that failed `AI_TRIES` times is left out until it changes or a person asks again.
    pub fn unclassified(&self, limit: usize) -> Vec<String> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut st) = conn.prepare(
            "SELECT t.id FROM cx_tickets t LEFT JOIN cx_ai a ON a.ticket = t.id WHERE (a.ticket IS NULL OR a.at = '') AND t.body <> '' \
AND NOT EXISTS (SELECT 1 FROM cx_ai_tries x WHERE x.ticket = t.id AND x.tries >= ?1) \
ORDER BY t.close_eff IS NOT NULL, t.created_at DESC LIMIT ?2",
        ) else {
            return vec![];
        };
        st.query_map(params![AI_TRIES, limit as i64], |r| r.get(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// One failed attempt. `down`: nothing else worked either, so the model itself may have been the cause.
    pub fn ai_failed(&self, ticket: &str, down: bool, error: &str) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO cx_ai_tries (ticket, tries, down, error, at) VALUES (?1, 1, ?2, ?3, ?4) \
ON CONFLICT(ticket) DO UPDATE SET tries = tries + 1, total = total + 1, down = excluded.down, error = excluded.error, at = excluded.at",
                params![ticket, down as i64, error, now()],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// The model works again: what failed while it was down gets its attempts back.
    pub fn ai_recovered(&self) -> Result<(), String> {
        self.conn()?
            .execute(
                "UPDATE cx_ai_tries SET tries = 0, down = 0 WHERE down = 1 AND total < ?",
                [AI_TRIES * 2],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Whether each of these failed before in a run where the model worked: the conversation is the cause, not the model.
    pub fn ai_known_bad(&self, tickets: &[&str]) -> bool {
        self.conn()
            .and_then(|c| {
                c.query_row(
                    "SELECT count(*) FROM cx_ai_tries WHERE down = 0 AND ticket IN (SELECT value FROM json_each(?))",
                    [json!(tickets).to_string()],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(err)
            })
            .is_ok_and(|n| n as usize == tickets.len())
    }

    pub fn clear_ai_tries(&self, ticket: Option<&str>) -> Result<(), String> {
        let conn = self.conn()?;
        match ticket {
            Some(t) => conn.execute("DELETE FROM cx_ai_tries WHERE ticket = ?", [t]),
            // Kept with no attempts: that it failed while others worked is still known.
            None => conn.execute("UPDATE cx_ai_tries SET tries = 0, total = 0", []),
        }
        .map(|_| ())
        .map_err(err)
    }

    /// The ones of `chunk` the model answered start over with no failed attempts.
    pub fn clear_tried(&self, chunk: &[String], left: &[String]) -> Result<(), String> {
        let done: Vec<&String> = chunk.iter().filter(|x| !left.contains(x)).collect();
        self.conn()?
            .execute(
                "DELETE FROM cx_ai_tries WHERE ticket IN (SELECT value FROM json_each(?))",
                [json!(done).to_string()],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Conversations given up on.
    pub fn ai_failures(&self) -> i64 {
        self.conn()
            .and_then(|c| {
                c.query_row(
                    "SELECT count(*) FROM cx_ai_tries WHERE tries >= ?",
                    [AI_TRIES],
                    |r| r.get(0),
                )
                .map_err(err)
            })
            .unwrap_or(0)
    }

    /// After the type lists changed, the newest conversations whose value left its list, or that had none on a list
    /// that grew, go back to the model. Older ones keep the value they were counted with.
    pub fn requeue_types(&self, old: &Types, new: &Types) -> Result<usize, String> {
        let conn = self.conn()?;
        let mut cond: Vec<String> = vec![];
        for axis in AXES {
            if old.of(axis) == new.of(axis) {
                continue;
            }
            let list = json!(new.of(axis)).to_string().replace('\'', "''");
            cond.push(format!(
                "(a.{axis} IS NOT NULL AND a.{axis} NOT IN (SELECT value FROM json_each('{list}')))"
            ));
            if new.of(axis).iter().any(|v| !old.of(axis).contains(v)) {
                cond.push(format!("a.{axis} IS NULL"));
            }
        }
        if cond.is_empty() {
            return Ok(0);
        }
        conn.execute(
            &format!(
                "UPDATE cx_ai SET at = '' WHERE ticket IN (SELECT a.ticket FROM cx_ai a JOIN cx_tickets t ON t.id = a.ticket \
WHERE a.at <> '' AND ({}) ORDER BY t.created_at DESC LIMIT {REQUEUE_MAX})",
                cond.join(" OR ")
            ),
            [],
        )
        .map_err(err)
    }

    // ---------- people and accounts ----------

    pub fn upsert_accounts(&self, list: &[Account]) -> Result<(), String> {
        let conn = self.conn()?;
        for a in list {
            conn.execute(
                "INSERT INTO cx_accounts (id, source, ext_id, name, email, kind) VALUES (?, ?, ?, ?, ?, ?)
ON CONFLICT(id) DO UPDATE SET name = excluded.name, email = excluded.email,
kind = CASE WHEN cx_accounts.kind = 'agent' THEN excluded.kind ELSE cx_accounts.kind END",
                params![a.id, a.source, a.ext_id, a.name, a.email, a.kind],
            )
            .map_err(err)?;
        }
        self.link_unlinked()
    }

    /// Accounts without a person get the person with the same name (or a new one). Bots stay unlinked.
    pub fn link_unlinked(&self) -> Result<(), String> {
        let conn = self.conn()?;
        let list: Vec<(String, String)> = {
            let mut st = conn
                .prepare("SELECT id, name FROM cx_accounts WHERE person = '' AND kind = 'agent' AND name <> ''")
                .map_err(err)?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(err)?
                .flatten()
                .collect()
        };
        for (id, name) in list {
            let person: Option<String> = conn
                .query_row("SELECT id FROM cx_people WHERE name = ?", [&name], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(err)?;
            let person = match person {
                Some(p) => p,
                None => {
                    let p = new_id();
                    let pos: i64 = conn
                        .query_row("SELECT coalesce(max(pos), 0) + 1 FROM cx_people", [], |r| {
                            r.get(0)
                        })
                        .map_err(err)?;
                    conn.execute(
                        "INSERT INTO cx_people (id, pos, name) VALUES (?, ?, ?)",
                        params![p, pos, name],
                    )
                    .map_err(err)?;
                    p
                }
            };
            conn.execute(
                "UPDATE cx_accounts SET person = ? WHERE id = ?",
                params![person, id],
            )
            .map_err(err)?;
        }
        Ok(())
    }

    pub fn people(&self) -> Vec<Person> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut st) = conn
            .prepare("SELECT id, name, affiliation, vendor, excluded FROM cx_people ORDER BY pos")
        else {
            return vec![];
        };
        st.query_map([], |r| {
            Ok(Person {
                id: r.get(0)?,
                name: r.get(1)?,
                affiliation: r.get(2)?,
                vendor: r.get(3)?,
                excluded: r.get::<_, i64>(4)? == 1,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    pub fn accounts(&self) -> Vec<Account> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut st) = conn.prepare(
            "SELECT id, source, ext_id, name, email, kind, person, excluded FROM cx_accounts ORDER BY source, name",
        ) else {
            return vec![];
        };
        st.query_map([], |r| {
            Ok(Account {
                id: r.get(0)?,
                source: r.get(1)?,
                ext_id: r.get(2)?,
                name: r.get(3)?,
                email: r.get(4)?,
                kind: r.get(5)?,
                person: r.get(6)?,
                excluded: r.get::<_, i64>(7)? == 1,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    pub fn save_person(&self, p: &Person) -> Result<(), String> {
        let conn = self.conn()?;
        let pos: i64 = conn
            .query_row("SELECT coalesce(max(pos), 0) + 1 FROM cx_people", [], |r| {
                r.get(0)
            })
            .map_err(err)?;
        conn.execute(
            "INSERT INTO cx_people (id, pos, name, affiliation, vendor, excluded) VALUES (?, ?, ?, ?, ?, ?)
ON CONFLICT(id) DO UPDATE SET name = excluded.name, affiliation = excluded.affiliation, vendor = excluded.vendor, excluded = excluded.excluded",
            params![p.id, pos, p.name, p.affiliation, p.vendor, p.excluded as i64],
        )
        .map(|_| ())
        .map_err(err)
    }

    pub fn link_account(
        &self,
        account: &str,
        person: &str,
        kind: &str,
        excluded: bool,
    ) -> Result<(), String> {
        let n = self
            .conn()?
            .execute(
                "UPDATE cx_accounts SET person = ?, kind = ?, excluded = ? WHERE id = ?",
                params![person, kind, excluded as i64, account],
            )
            .map_err(err)?;
        if n == 0 {
            return Err("error.not_found".into());
        }
        Ok(())
    }

    /// Moves every account of `from` to `into` and removes `from`.
    pub fn merge_person(&self, from: &str, into: &str) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "UPDATE cx_accounts SET person = ? WHERE person = ?",
            params![into, from],
        )
        .map_err(err)?;
        conn.execute("DELETE FROM cx_people WHERE id = ?", [from])
            .map_err(err)?;
        Ok(())
    }

    // ---------- connectors and runs ----------

    pub fn connector(&self, kind: &str) -> Connector {
        self.conn()
            .ok()
            .and_then(|c| {
                c.query_row("SELECT data FROM cx_connectors WHERE id = ?", [kind], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .ok()
                .flatten()
            })
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| Connector {
                kind: kind.into(),
                ..Default::default()
            })
    }

    pub fn put_connector(&self, c: &Connector) -> Result<(), String> {
        let s = serde_json::to_string(c).map_err(err)?;
        self.conn()?
            .execute(
                "INSERT INTO cx_connectors (id, data) VALUES (?, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                params![c.kind, s],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn start_run(&self, connector: &str, manual: bool) -> Result<Run, String> {
        let r = Run {
            id: new_id(),
            connector: connector.into(),
            started_at: now(),
            status: "running".into(),
            manual,
            ..Default::default()
        };
        self.conn()?
            .execute(
                "INSERT INTO cx_runs (id, connector, started_at, status, manual) VALUES (?, ?, ?, ?, ?)",
                params![r.id, r.connector, r.started_at, r.status, manual as i64],
            )
            .map_err(err)?;
        Ok(r)
    }

    pub fn end_run(&self, r: &Run) -> Result<(), String> {
        self.conn()?
            .execute(
                "UPDATE cx_runs SET ended_at = ?, status = ?, new_rows = ?, updated_rows = ?, error = ? WHERE id = ?",
                params![r.ended_at, r.status, r.new_rows, r.updated_rows, r.error, r.id],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn runs(&self, connector: &str, limit: i64) -> Vec<Run> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut st) = conn.prepare(
            "SELECT id, connector, started_at, ended_at, status, new_rows, updated_rows, manual, error FROM cx_runs
WHERE connector = ? ORDER BY started_at DESC, rowid DESC LIMIT ?",
        ) else {
            return vec![];
        };
        st.query_map(params![connector, limit], |r| {
            Ok(Run {
                id: r.get(0)?,
                connector: r.get(1)?,
                started_at: r.get(2)?,
                ended_at: r.get(3)?,
                status: r.get(4)?,
                new_rows: r.get(5)?,
                updated_rows: r.get(6)?,
                manual: r.get::<_, i64>(7)? == 1,
                error: r.get(8)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// A run that was going when the app quit is shown as failed.
    pub fn fail_open_runs(&self) {
        if let Ok(c) = self.conn() {
            let _ = c.execute(
                "UPDATE cx_runs SET status = 'failed', error = 'error.interrupted', ended_at = ? WHERE status = 'running'",
                [now()],
            );
        }
    }

    // ---------- quality ----------

    pub fn qa(&self, ticket: &str) -> Option<(i64, Option<f64>, Vec<QaItem>, String)> {
        let conn = self.conn().ok()?;
        conn.query_row(
            "SELECT version, total, items, at FROM cx_qa WHERE ticket = ?",
            [ticket],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                    r.get(3)?,
                ))
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn put_qa(
        &self,
        ticket: &str,
        version: i64,
        total: Option<f64>,
        items: &[QaItem],
        error: Option<&str>,
    ) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO cx_qa (ticket, version, total, items, at, error) VALUES (?, ?, ?, ?, ?, ?)
ON CONFLICT(ticket) DO UPDATE SET version = excluded.version, total = excluded.total, items = excluded.items, at = excluded.at, error = excluded.error",
                params![ticket, version, total, serde_json::to_string(items).map_err(err)?, now(), error],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn add_qa_edit(
        &self,
        ticket: &str,
        criterion: &str,
        before: Option<f64>,
        after: f64,
        reason: &str,
    ) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO cx_qa_edits (id, ticket, criterion, before, after, reason, at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                params![new_id(), ticket, criterion, before, after, reason, now()],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn qa_edits(&self, ticket: &str) -> Vec<Value> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut st) = conn.prepare(
            "SELECT criterion, before, after, reason, at FROM cx_qa_edits WHERE ticket = ? ORDER BY at, rowid",
        ) else {
            return vec![];
        };
        st.query_map([ticket], |r| {
            Ok(json!({ "criterion": r.get::<_, String>(0)?, "before": r.get::<_, Option<f64>>(1)?,
                "after": r.get::<_, f64>(2)?, "reason": r.get::<_, String>(3)?, "at": r.get::<_, String>(4)? }))
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Closed conversations without a check for this criteria version, newest first.
    pub fn qa_pending(&self, version: i64, target: &str, limit: usize) -> Vec<String> {
        let Ok(conn) = self.conn() else { return vec![] };
        let cond = match target {
            "all" => String::new(),
            "angry" => " AND coalesce(a.angry, 0) = 1".into(),
            c if CHANNELS.contains(&c) => format!(" AND t.channel = '{c}'"),
            _ => String::new(),
        };
        let sql = format!(
            "SELECT t.id FROM cx_tickets t LEFT JOIN cx_qa q ON q.ticket = t.id LEFT JOIN cx_ai a ON a.ticket = t.id
WHERE t.close_eff IS NOT NULL AND t.inbound = 1 AND (q.ticket IS NULL OR q.version < ?){cond}
AND EXISTS (SELECT 1 FROM cx_messages m WHERE m.ticket = t.id AND m.sender = 'agent') ORDER BY t.created_at DESC LIMIT ?"
        );
        let Ok(mut st) = conn.prepare(&sql) else {
            return vec![];
        };
        st.query_map(params![version, limit as i64], |r| r.get(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn qa_counts(&self, version: i64) -> (i64, i64) {
        let Ok(conn) = self.conn() else { return (0, 0) };
        let done = conn
            .query_row(
                "SELECT count(*) FROM cx_qa WHERE version = ? AND total IS NOT NULL",
                [version],
                |r| r.get(0),
            )
            .unwrap_or(0);
        (done, 0)
    }

    // ---------- orders and marks ----------

    pub fn replace_orders(
        &self,
        rows: &[(String, String, String, f64, bool)],
    ) -> Result<usize, String> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        tx.execute("DELETE FROM cx_orders", []).map_err(err)?;
        for (id, cust, at, amount, refunded) in rows {
            tx.execute(
                "INSERT OR REPLACE INTO cx_orders (id, customer_key, at, amount, refunded) VALUES (?, ?, ?, ?, ?)",
                params![id, cust, at, amount, *refunded as i64],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        Ok(rows.len())
    }

    pub fn order_count(&self) -> i64 {
        self.conn()
            .and_then(|c| {
                c.query_row("SELECT count(*) FROM cx_orders", [], |r| r.get(0))
                    .map_err(err)
            })
            .unwrap_or(0)
    }

    pub fn marks(&self, axis: &str) -> Vec<Value> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut st) =
            conn.prepare("SELECT id, value, day, note FROM cx_marks WHERE axis = ? ORDER BY day")
        else {
            return vec![];
        };
        st.query_map([axis], |r| {
            Ok(json!({ "id": r.get::<_, String>(0)?, "value": r.get::<_, String>(1)?, "day": r.get::<_, String>(2)?, "note": r.get::<_, String>(3)? }))
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    pub fn save_mark(
        &self,
        axis: &str,
        value: &str,
        day: &str,
        note: &str,
    ) -> Result<String, String> {
        let id = new_id();
        self.conn()?
            .execute(
                "INSERT INTO cx_marks (id, axis, value, day, note) VALUES (?, ?, ?, ?, ?)",
                params![id, axis, value, day, note],
            )
            .map_err(err)?;
        Ok(id)
    }

    pub fn delete_mark(&self, id: &str) -> Result<(), String> {
        self.conn()?
            .execute("DELETE FROM cx_marks WHERE id = ?", [id])
            .map(|_| ())
            .map_err(err)
    }
}
