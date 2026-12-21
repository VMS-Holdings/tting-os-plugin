use crate::model::{Decision, Judgment, Rec};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Schema changes, numbered like `migrations/NNNN_*.sql`. The app applies them before it starts the plugin;
/// the plugin applies any still missing so it also runs on its own (tests, MCP without the shim).
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/0001_init.sql")];

/// `TTING_TASK_MANAGER_PLUGIN_DB` (or `host.db_path`), else `<data>/action_assist.sqlite`.
pub fn db_path(data: &Path, given: Option<&str>) -> PathBuf {
    given
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var("TTING_TASK_MANAGER_PLUGIN_DB").ok().filter(|s| !s.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| data.join("action_assist.sqlite"))
}

fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if found >= MIGRATIONS.len() as i64 {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (n, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", n as i64 + 1)?;
    }
    tx.commit()
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn parse<T: serde::de::DeserializeOwned>(rows: Vec<String>) -> Vec<T> {
    rows.into_iter().filter_map(|s| serde_json::from_str(&s).ok()).collect()
}

#[derive(Clone)]
pub struct Store {
    pub db: PathBuf,
}

impl Store {
    pub fn new(db: &Path) -> Self {
        Store { db: db.to_path_buf() }
    }

    pub fn conn(&self) -> Result<Connection, String> {
        if let Some(dir) = self.db.parent() {
            fs::create_dir_all(dir).map_err(err)?;
        }
        let mut conn = Connection::open(&self.db).map_err(err)?;
        conn.busy_timeout(Duration::from_secs(10)).map_err(err)?;
        migrate(&mut conn).map_err(err)?;
        Ok(conn)
    }

    fn strings(&self, sql: &str, p: impl rusqlite::Params) -> Vec<String> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare(sql) else { return vec![] };
        stmt.query_map(p, |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    // ---------- recommendations ----------

    pub fn put_rec(&self, r: &Rec) -> Result<(), String> {
        let conn = self.conn()?;
        let text = serde_json::to_string(r).map_err(err)?;
        let alert = r.source.alert.as_ref().map(|a| a.id.clone()).unwrap_or_default();
        conn.execute(
            "INSERT INTO recs (id, kind, at, status, alert, metric, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET status = excluded.status, alert = excluded.alert, metric = excluded.metric, data = excluded.data",
            params![r.id, r.kind, r.at, r.status, alert, r.source.metric, text],
        )
        .map_err(err)?;
        Ok(())
    }

    pub fn rec(&self, id: &str) -> Option<Rec> {
        let conn = self.conn().ok()?;
        let s: String = conn.query_row("SELECT data FROM recs WHERE id = ?1", [id], |r| r.get(0)).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn recs(&self, kind: Option<&str>, limit: usize) -> Vec<Rec> {
        parse(self.strings("SELECT data FROM recs WHERE (?1 IS NULL OR kind = ?1) ORDER BY at DESC, id DESC LIMIT ?2", params![kind, limit as i64]))
    }

    pub fn recs_with_status(&self, status: &str) -> Vec<Rec> {
        parse(self.strings("SELECT data FROM recs WHERE status = ?1 ORDER BY at, id", [status]))
    }

    /// Newest run for an alert, or for a metric when `alert` is empty.
    pub fn latest(&self, kind: &str, alert: &str, metric: &str) -> Option<Rec> {
        let rows = if !alert.is_empty() {
            self.strings("SELECT data FROM recs WHERE kind = ?1 AND alert = ?2 ORDER BY at DESC, id DESC LIMIT 1", params![kind, alert])
        } else {
            self.strings("SELECT data FROM recs WHERE kind = ?1 AND alert = '' AND metric = ?2 ORDER BY at DESC, id DESC LIMIT 1", params![kind, metric])
        };
        parse(rows).into_iter().next()
    }

    pub fn delete_rec(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn()?;
        Ok(conn.execute("DELETE FROM recs WHERE id = ?1", [id]).map_err(err)? > 0)
    }

    // ---------- decisions ----------

    pub fn decisions(&self) -> Vec<Decision> {
        parse(self.strings("SELECT data FROM decisions ORDER BY pos, id", []))
    }

    pub fn decision(&self, id: &str) -> Option<Decision> {
        let conn = self.conn().ok()?;
        let s: String = conn.query_row("SELECT data FROM decisions WHERE id = ?1", [id], |r| r.get(0)).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn put_decision(&self, d: &Decision) -> Result<(), String> {
        let conn = self.conn()?;
        let text = serde_json::to_string(d).map_err(err)?;
        let pos: i64 = conn.query_row("SELECT COALESCE(MAX(pos), 0) + 1 FROM decisions", [], |r| r.get(0)).map_err(err)?;
        conn.execute(
            "INSERT INTO decisions (id, pos, data) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            params![d.id, pos, text],
        )
        .map_err(err)?;
        Ok(())
    }

    pub fn delete_decision(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn()?;
        conn.execute("DELETE FROM judgments WHERE decision = ?1", [id]).map_err(err)?;
        Ok(conn.execute("DELETE FROM decisions WHERE id = ?1", [id]).map_err(err)? > 0)
    }

    // ---------- judgments ----------

    pub fn put_judgment(&self, j: &Judgment) -> Result<(), String> {
        let conn = self.conn()?;
        let text = serde_json::to_string(j).map_err(err)?;
        conn.execute(
            "INSERT INTO judgments (decision, key, status, at, decided_at, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(decision, key) DO UPDATE SET status = excluded.status, at = excluded.at, decided_at = excluded.decided_at, data = excluded.data",
            params![j.decision, j.key, j.status, j.at, j.decided_at.clone().unwrap_or_default(), text],
        )
        .map_err(err)?;
        Ok(())
    }

    pub fn judgment(&self, decision: &str, key: &str) -> Option<Judgment> {
        let conn = self.conn().ok()?;
        let s: Option<String> =
            conn.query_row("SELECT data FROM judgments WHERE decision = ?1 AND key = ?2", [decision, key], |r| r.get(0)).optional().ok()?;
        s.and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn known_keys(&self, decision: &str) -> std::collections::HashSet<String> {
        self.strings("SELECT key FROM judgments WHERE decision = ?1", [decision]).into_iter().collect()
    }

    pub fn pending(&self, decision: &str, limit: usize) -> Vec<Judgment> {
        parse(self.strings("SELECT data FROM judgments WHERE decision = ?1 AND status = 'pending' ORDER BY at DESC, key DESC LIMIT ?2", params![decision, limit as i64]))
    }

    /// Chosen records, newest choice first.
    pub fn decided(&self, decision: &str, limit: usize) -> Vec<Judgment> {
        parse(self.strings(
            "SELECT data FROM judgments WHERE decision = ?1 AND status IN ('picked', 'fixed') ORDER BY decided_at DESC, key DESC LIMIT ?2",
            params![decision, limit as i64],
        ))
    }

    pub fn count(&self, decision: &str, pending: bool) -> i64 {
        let Ok(conn) = self.conn() else { return 0 };
        let sql = if pending {
            "SELECT COUNT(*) FROM judgments WHERE decision = ?1 AND status = 'pending'"
        } else {
            "SELECT COUNT(*) FROM judgments WHERE decision = ?1 AND status IN ('picked', 'fixed')"
        };
        conn.query_row(sql, [decision], |r| r.get(0)).unwrap_or(0)
    }

    // ---------- kv ----------

    pub fn kv_put(&self, key: &str, value: &Value) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value.to_string()],
        )
        .map_err(err)?;
        Ok(())
    }

    pub fn kv_get(&self, key: &str) -> Option<Value> {
        let conn = self.conn().ok()?;
        let s: Option<String> = conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0)).optional().ok()?;
        s.and_then(|s| serde_json::from_str(&s).ok())
    }
}
