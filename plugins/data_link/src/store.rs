use crate::model::{AiProperty, Approval, Column, Metric, Object, Source};
use crate::util::{ident, now};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, types::Value as Sql};
use serde::{Serialize, de::DeserializeOwned};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Schema changes, numbered like `migrations/NNNN_*.sql`. The app applies them before it starts the plugin;
/// the plugin applies any still missing so it also runs on its own (tests, MCP without the shim).
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/0001_init.sql")];

/// `TTING_TASK_MANAGER_PLUGIN_DB` (or `host.db_path`), else `<data>/data_link.sqlite`.
pub fn db_path(data: &Path, given: Option<&str>) -> PathBuf {
    given
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("TTING_TASK_MANAGER_PLUGIN_DB")
                .ok()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| data.join("data_link.sqlite"))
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

pub fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
    pub db: PathBuf,
}

/// Tables that hold one JSON document per row.
#[derive(Clone, Copy)]
pub enum Docs {
    Sources,
    Objects,
    Metrics,
    AiProperties,
}

impl Docs {
    fn table(self) -> &'static str {
        match self {
            Docs::Sources => "sources",
            Docs::Objects => "objects",
            Docs::Metrics => "metrics",
            Docs::AiProperties => "ai_properties",
        }
    }
}

pub struct AiValue {
    pub key: String,
    pub value: Option<String>,
    pub confidence: Option<f64>,
    pub feedback: Option<String>,
    pub fixed: Option<String>,
    pub approved: bool,
    pub input: Option<String>,
    pub at: String,
}

impl AiValue {
    pub fn current(&self) -> Option<&str> {
        self.fixed.as_deref().or(self.value.as_deref())
    }
}

impl Store {
    pub fn new(root: &Path, db: &Path) -> Self {
        Store { root: root.to_path_buf(), db: db.to_path_buf() }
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

    pub fn list<T: DeserializeOwned>(&self, docs: Docs) -> Vec<T> {
        let Ok(conn) = self.conn() else { return vec![] };
        let sql = format!("SELECT data FROM {} ORDER BY pos, id", docs.table());
        let Ok(mut stmt) = conn.prepare(&sql) else { return vec![] };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().filter_map(|s| serde_json::from_str(&s).ok()).collect())
            .unwrap_or_default()
    }

    pub fn get<T: DeserializeOwned>(&self, docs: Docs, id: &str) -> Option<T> {
        let conn = self.conn().ok()?;
        let sql = format!("SELECT data FROM {} WHERE id = ?1", docs.table());
        let s: String = conn.query_row(&sql, [id], |r| r.get(0)).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn put<T: Serialize>(&self, docs: Docs, id: &str, doc: &T) -> Result<(), String> {
        let text = serde_json::to_string(doc).map_err(err)?;
        let conn = self.conn()?;
        let t = docs.table();
        conn.execute(
            &format!(
                "INSERT INTO {t} (id, pos, data) VALUES (?1, (SELECT coalesce(max(pos), 0) + 1 FROM {t}), ?2)
                 ON CONFLICT (id) DO UPDATE SET data = excluded.data"
            ),
            params![id, text],
        )
        .map(|_| ())
        .map_err(err)
    }

    pub fn delete(&self, docs: Docs, id: &str) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(&format!("DELETE FROM {} WHERE id = ?1", docs.table()), [id])
            .map(|_| ())
            .map_err(err)
    }

    pub fn sources(&self) -> Vec<Source> {
        self.list(Docs::Sources)
    }
    pub fn source(&self, id: &str) -> Option<Source> {
        self.get(Docs::Sources, id)
    }
    pub fn objects(&self) -> Vec<Object> {
        self.list(Docs::Objects)
    }
    pub fn object(&self, id: &str) -> Option<Object> {
        self.get(Docs::Objects, id)
    }
    pub fn metrics(&self) -> Vec<Metric> {
        self.list(Docs::Metrics)
    }
    pub fn metric(&self, id: &str) -> Option<Metric> {
        self.get(Docs::Metrics, id)
    }
    pub fn ai_properties(&self) -> Vec<AiProperty> {
        self.list(Docs::AiProperties)
    }
    pub fn ai_property(&self, id: &str) -> Option<AiProperty> {
        self.get(Docs::AiProperties, id)
    }

    pub fn kv_get(&self, key: &str) -> Option<serde_json::Value> {
        let conn = self.conn().ok()?;
        let s: String = conn
            .query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0))
            .ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn kv_put(&self, key: &str, value: &serde_json::Value) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, value.to_string()],
            )
            .map(|_| ())
            .map_err(err)
    }

    // ---- imported rows ----

    /// Replaces a data table with these columns and rows in one transaction. Values are already typed.
    pub fn replace_table(&self, table: &str, columns: &[Column], rows: &[Vec<Sql>]) -> Result<(), String> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(err)?;
        tx.execute_batch(&format!("DROP TABLE IF EXISTS {}", ident(table))).map_err(err)?;
        let defs: Vec<String> = columns
            .iter()
            .map(|c| {
                let ty = match c.kind.as_str() {
                    "number" => "REAL",
                    _ => "TEXT",
                };
                format!("{} {ty}", ident(&c.name))
            })
            .collect();
        tx.execute_batch(&format!("CREATE TABLE {} ({})", ident(table), defs.join(", ")))
            .map_err(err)?;
        if !columns.is_empty() {
            let marks = vec!["?"; columns.len()].join(", ");
            let mut stmt = tx
                .prepare(&format!("INSERT INTO {} VALUES ({marks})", ident(table)))
                .map_err(err)?;
            for row in rows {
                stmt.execute(rusqlite::params_from_iter(row.iter())).map_err(err)?;
            }
        }
        tx.commit().map_err(err)
    }

    pub fn drop_table(&self, table: &str) {
        if let Ok(conn) = self.conn() {
            let _ = conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", ident(table)));
        }
    }

    // ---- AI values ----

    fn ai_row(r: &rusqlite::Row) -> rusqlite::Result<AiValue> {
        Ok(AiValue {
            key: r.get(0)?,
            value: r.get(1)?,
            confidence: r.get(2)?,
            feedback: r.get(3)?,
            fixed: r.get(4)?,
            approved: r.get::<_, i64>(5)? != 0,
            input: r.get(6)?,
            at: r.get(7)?,
        })
    }

    const AI_COLS: &'static str = "row_key, value, confidence, feedback, fixed, approved, input, at";

    pub fn ai_keys(&self, prop: &str) -> std::collections::HashSet<String> {
        let Ok(conn) = self.conn() else { return Default::default() };
        let Ok(mut stmt) = conn.prepare("SELECT row_key FROM ai_values WHERE prop = ?1") else {
            return Default::default();
        };
        stmt.query_map([prop], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn ai_values(&self, prop: &str, keys: Option<&[String]>) -> Vec<AiValue> {
        let Ok(conn) = self.conn() else { return vec![] };
        match keys {
            Some(keys) => {
                let mut out = Vec::new();
                for chunk in keys.chunks(500) {
                    let marks = vec!["?"; chunk.len()].join(", ");
                    let sql = format!(
                        "SELECT {} FROM ai_values WHERE prop = ? AND row_key IN ({marks})",
                        Self::AI_COLS
                    );
                    let Ok(mut stmt) = conn.prepare(&sql) else { continue };
                    let mut args: Vec<&str> = vec![prop];
                    args.extend(chunk.iter().map(String::as_str));
                    if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(args), Self::ai_row) {
                        out.extend(rows.flatten());
                    }
                }
                out
            }
            None => {
                let sql = format!("SELECT {} FROM ai_values WHERE prop = ?1 ORDER BY at DESC", Self::AI_COLS);
                let Ok(mut stmt) = conn.prepare(&sql) else { return vec![] };
                stmt.query_map([prop], Self::ai_row)
                    .map(|rows| rows.flatten().collect())
                    .unwrap_or_default()
            }
        }
    }

    pub fn ai_value(&self, prop: &str, key: &str) -> Option<AiValue> {
        let conn = self.conn().ok()?;
        let sql = format!("SELECT {} FROM ai_values WHERE prop = ?1 AND row_key = ?2", Self::AI_COLS);
        conn.query_row(&sql, [prop, key], Self::ai_row).optional().ok().flatten()
    }

    pub fn ai_save(&self, prop: &str, key: &str, value: &str, confidence: f64, input: &str) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO ai_values (prop, row_key, value, confidence, input, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (prop, row_key) DO UPDATE SET value = excluded.value, confidence = excluded.confidence,
                   input = excluded.input, at = excluded.at, feedback = NULL, fixed = NULL, approved = 0",
                params![prop, key, value, confidence, input, now()],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn ai_feedback(&self, prop: &str, key: &str, feedback: Option<&str>, fixed: Option<&str>, approved: bool) -> Result<usize, String> {
        self.conn()?
            .execute(
                "UPDATE ai_values SET feedback = ?3, fixed = ?4, approved = ?5 WHERE prop = ?1 AND row_key = ?2",
                params![prop, key, feedback, fixed, approved as i64],
            )
            .map_err(err)
    }

    pub fn ai_delete(&self, prop: &str, keys: Option<&[String]>) -> Result<(), String> {
        let conn = self.conn()?;
        match keys {
            None => conn.execute("DELETE FROM ai_values WHERE prop = ?1", [prop]).map(|_| ()).map_err(err),
            Some(keys) => {
                for k in keys {
                    conn.execute("DELETE FROM ai_values WHERE prop = ?1 AND row_key = ?2", [prop, k.as_str()])
                        .map_err(err)?;
                }
                Ok(())
            }
        }
    }

    /// `(values, ok, fixed)` counts for one AI property.
    pub fn ai_counts(&self, prop: &str) -> (i64, i64, i64) {
        let Ok(conn) = self.conn() else { return (0, 0, 0) };
        conn.query_row(
            "SELECT count(*), coalesce(sum(feedback = 'ok'), 0), coalesce(sum(feedback = 'fixed'), 0) FROM ai_values WHERE prop = ?1",
            [prop],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0, 0, 0))
    }

    /// Approved fixes, newest first: the examples the next prompt shows the model.
    pub fn ai_examples(&self, prop: &str, limit: usize) -> Vec<AiValue> {
        let Ok(conn) = self.conn() else { return vec![] };
        let sql = format!(
            "SELECT {} FROM ai_values WHERE prop = ?1 AND feedback = 'fixed' AND approved = 1 AND input IS NOT NULL ORDER BY at DESC LIMIT ?2",
            Self::AI_COLS
        );
        let Ok(mut stmt) = conn.prepare(&sql) else { return vec![] };
        stmt.query_map(params![prop, limit as i64], Self::ai_row)
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Counts per current value (fixed first), for the criteria table.
    pub fn ai_value_counts(&self, prop: &str, since: Option<&str>) -> Vec<(String, i64)> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare(
            "SELECT coalesce(fixed, value) AS v, count(*) FROM ai_values WHERE prop = ?1 AND (?2 IS NULL OR at >= ?2) AND v IS NOT NULL GROUP BY v ORDER BY 2 DESC",
        ) else {
            return vec![];
        };
        stmt.query_map(params![prop, since], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    // ---- approvals ----

    pub fn approvals(&self, status: Option<&str>) -> Vec<Approval> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) =
            conn.prepare("SELECT data FROM approvals WHERE (?1 IS NULL OR status = ?1) ORDER BY at DESC LIMIT 500")
        else {
            return vec![];
        };
        stmt.query_map([status], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().filter_map(|s| serde_json::from_str(&s).ok()).collect())
            .unwrap_or_default()
    }

    pub fn approval(&self, id: &str) -> Option<Approval> {
        let conn = self.conn().ok()?;
        let s: String = conn.query_row("SELECT data FROM approvals WHERE id = ?1", [id], |r| r.get(0)).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn pending_approval(&self, kind: &str, target: &str) -> Option<Approval> {
        let conn = self.conn().ok()?;
        let s: String = conn
            .query_row(
                "SELECT data FROM approvals WHERE kind = ?1 AND target = ?2 AND status = 'pending' ORDER BY at DESC LIMIT 1",
                [kind, target],
                |r| r.get(0),
            )
            .ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn save_approval(&self, a: &Approval) -> Result<(), String> {
        let text = serde_json::to_string(a).map_err(err)?;
        self.conn()?
            .execute(
                "INSERT INTO approvals (id, kind, target, status, at, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET status = excluded.status, data = excluded.data",
                params![a.id, a.kind, a.target, a.status, a.at, text],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn approval_counts(&self) -> (i64, i64, i64) {
        let Ok(conn) = self.conn() else { return (0, 0, 0) };
        conn.query_row(
            "SELECT coalesce(sum(status = 'pending'), 0), coalesce(sum(status = 'approved'), 0), coalesce(sum(status = 'rejected'), 0) FROM approvals",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0, 0, 0))
    }

    pub fn save_settings(&self, settings: &serde_json::Value) {
        let _ = self.kv_put("settings", settings);
        let _ = crate::util::write_atomic(&self.root.join("settings.json"), settings.to_string().as_bytes());
    }
}
