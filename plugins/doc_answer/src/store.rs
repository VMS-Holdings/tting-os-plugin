use crate::model::{Doc, Hit, KmsItem, Para, Scope};
use crate::util::now;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, types::Value as Sql};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Schema changes, numbered like `migrations/NNNN_*.sql`. The app applies them before it starts the plugin;
/// the plugin applies any still missing so it also runs on its own (tests, MCP without the shim).
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/0001_init.sql")];

/// Paragraph rowids are `doc * PARA_SLOTS + pos`, so a file's paragraphs are one rowid range.
pub const PARA_SLOTS: i64 = 100_000;

/// `TTING_TASK_MANAGER_PLUGIN_DB` (or `host.db_path`), else `<data>/doc_answer.sqlite`.
pub fn db_path(data: &Path, given: Option<&str>) -> PathBuf {
    given
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var("TTING_TASK_MANAGER_PLUGIN_DB").ok().filter(|s| !s.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| data.join("doc_answer.sqlite"))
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

fn scope_row(r: &rusqlite::Row) -> rusqlite::Result<Scope> {
    Ok(Scope {
        id: r.get(0)?,
        kind: r.get(1)?,
        vault: r.get(2)?,
        folder: r.get(3)?,
        path: r.get(4)?,
        name: r.get(5)?,
        enabled: r.get::<_, i64>(6)? != 0,
        status: r.get(7)?,
        error: r.get(8)?,
        changed: r.get(9)?,
        scanned_at: r.get(10)?,
        indexed_at: r.get(11)?,
        added_at: r.get(12)?,
    })
}

const SCOPE_COLS: &str = "id, kind, vault, folder, path, name, enabled, status, error, changed, scanned_at, indexed_at, added_at";

fn doc_row(r: &rusqlite::Row) -> rusqlite::Result<Doc> {
    Ok(Doc {
        id: r.get(0)?,
        scope: r.get(1)?,
        path: r.get(2)?,
        rel: r.get(3)?,
        hash: r.get(4)?,
        size: r.get(5)?,
        mtime: r.get(6)?,
        status: r.get(7)?,
        error: r.get(8)?,
        paras: r.get(9)?,
    })
}

const DOC_COLS: &str = "id, scope, path, rel, hash, size, mtime, status, error, paras";

/// `?, ?, ?` for an IN list.
fn marks(n: usize, from: usize) -> String {
    (0..n).map(|i| format!("?{}", i + from)).collect::<Vec<_>>().join(", ")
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

    // ---------- scopes ----------

    pub fn scopes(&self) -> Vec<Scope> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare(&format!("SELECT {SCOPE_COLS} FROM scopes ORDER BY kind DESC, pos")) else { return vec![] };
        stmt.query_map([], scope_row).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    pub fn scope(&self, id: &str) -> Option<Scope> {
        let conn = self.conn().ok()?;
        conn.query_row(&format!("SELECT {SCOPE_COLS} FROM scopes WHERE id = ?1"), [id], scope_row).optional().ok()?
    }

    pub fn put_scope(&self, s: &Scope) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO scopes (id, pos, kind, vault, folder, path, name, enabled, status, error, changed, scanned_at, indexed_at, added_at)
             VALUES (?1, (SELECT coalesce(max(pos), 0) + 1 FROM scopes), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, enabled = excluded.enabled, status = excluded.status,
               error = excluded.error, changed = excluded.changed, scanned_at = excluded.scanned_at, indexed_at = excluded.indexed_at",
            params![s.id, s.kind, s.vault, s.folder, s.path, s.name, s.enabled as i64, s.status, s.error, s.changed, s.scanned_at, s.indexed_at, s.added_at],
        )
        .map(|_| ())
        .map_err(err)
    }

    pub fn set_scope_status(&self, id: &str, status: &str, error: Option<&str>) {
        if let Ok(conn) = self.conn() {
            let _ = conn.execute("UPDATE scopes SET status = ?2, error = ?3 WHERE id = ?1", params![id, status, error]);
        }
    }

    /// Deletes the scope with its files and paragraphs.
    pub fn delete_scope(&self, id: &str) -> Result<(), String> {
        for d in self.docs(id) {
            self.delete_doc(d.id)?;
        }
        let conn = self.conn()?;
        conn.execute("DELETE FROM scopes WHERE id = ?1", [id]).map(|_| ()).map_err(err)
    }

    // ---------- files and paragraphs ----------

    pub fn docs(&self, scope: &str) -> Vec<Doc> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare(&format!("SELECT {DOC_COLS} FROM docs WHERE scope = ?1 ORDER BY rel")) else { return vec![] };
        stmt.query_map([scope], doc_row).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// Writes a file's paragraphs in one transaction: the old ones go, the new ones come in.
    pub fn put_doc(&self, doc: &Doc, paras: &[Para]) -> Result<i64, String> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(err)?;
        let id: i64 = match tx
            .query_row("SELECT id FROM docs WHERE scope = ?1 AND path = ?2", params![doc.scope, doc.path], |r| r.get(0))
            .optional()
            .map_err(err)?
        {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO docs (scope, path, rel, hash, size, mtime, status, paras, indexed_at) VALUES (?1, ?2, ?3, '', 0, 0, 'pending', 0, ?4)",
                    params![doc.scope, doc.path, doc.rel, now()],
                )
                .map_err(err)?;
                tx.last_insert_rowid()
            }
        };
        tx.execute("DELETE FROM paras WHERE rowid >= ?1 AND rowid < ?2", params![id * PARA_SLOTS, (id + 1) * PARA_SLOTS]).map_err(err)?;
        {
            let mut ins = tx.prepare("INSERT INTO paras (rowid, text, doc, scope, pos, loc) VALUES (?1, ?2, ?3, ?4, ?5, ?6)").map_err(err)?;
            for (pos, p) in paras.iter().take(PARA_SLOTS as usize - 1).enumerate() {
                ins.execute(params![id * PARA_SLOTS + pos as i64, p.text, id, doc.scope, pos as i64, p.loc]).map_err(err)?;
            }
        }
        tx.execute(
            "UPDATE docs SET rel = ?2, hash = ?3, size = ?4, mtime = ?5, status = ?6, error = ?7, paras = ?8, indexed_at = ?9 WHERE id = ?1",
            params![id, doc.rel, doc.hash, doc.size, doc.mtime, doc.status, doc.error, paras.len().min(PARA_SLOTS as usize - 1) as i64, now()],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(id)
    }

    /// The file did not change (same hash): only its time is kept.
    pub fn touch_doc(&self, id: i64, mtime: i64) {
        if let Ok(conn) = self.conn() {
            let _ = conn.execute("UPDATE docs SET mtime = ?2 WHERE id = ?1", params![id, mtime]);
        }
    }

    pub fn delete_doc(&self, id: i64) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute("DELETE FROM paras WHERE rowid >= ?1 AND rowid < ?2", params![id * PARA_SLOTS, (id + 1) * PARA_SLOTS]).map_err(err)?;
        conn.execute("DELETE FROM docs WHERE id = ?1", [id]).map(|_| ()).map_err(err)
    }

    /// Files, paragraphs and the newest index time over the given scopes.
    pub fn totals(&self, scopes: &[String]) -> (i64, i64) {
        if scopes.is_empty() {
            return (0, 0);
        }
        let Ok(conn) = self.conn() else { return (0, 0) };
        let sql = format!("SELECT count(*), coalesce(sum(paras), 0) FROM docs WHERE status = 'ok' AND scope IN ({})", marks(scopes.len(), 1));
        conn.query_row(&sql, rusqlite::params_from_iter(scopes.iter()), |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0))
    }

    /// Paragraph count and mean length over the scopes, for BM25.
    pub fn para_stats(&self, scopes: &[String]) -> (f64, f64) {
        if scopes.is_empty() {
            return (0.0, 1.0);
        }
        let Ok(conn) = self.conn() else { return (0.0, 1.0) };
        let sql = format!("SELECT count(*), coalesce(avg(length(text)), 1) FROM paras WHERE scope IN ({})", marks(scopes.len(), 1));
        conn.query_row(&sql, rusqlite::params_from_iter(scopes.iter()), |r| Ok((r.get::<_, i64>(0)? as f64, r.get::<_, f64>(1)?)))
            .unwrap_or((0.0, 1.0))
    }

    /// Paragraphs that contain `term`, with how many there are in all. Terms of 3 characters or more use the
    /// trigram index; shorter ones (Korean two-syllable words) fall back to LIKE.
    pub fn candidates(&self, term: &str, scopes: &[String], limit: usize) -> (Vec<Hit>, f64) {
        if scopes.is_empty() || term.is_empty() {
            return (vec![], 0.0);
        }
        let Ok(conn) = self.conn() else { return (vec![], 0.0) };
        let trigram = term.chars().count() >= 3;
        let cond = if trigram { "paras MATCH ?1" } else { "text LIKE ?1 ESCAPE '\\'" };
        let arg = if trigram {
            format!("\"{}\"", term.replace('"', "\"\""))
        } else {
            format!("%{}%", term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))
        };
        let mut binds: Vec<Sql> = vec![Sql::Text(arg)];
        binds.extend(scopes.iter().map(|s| Sql::Text(s.clone())));
        let scope_in = marks(scopes.len(), 2);
        let df: f64 = conn
            .query_row(&format!("SELECT count(*) FROM paras WHERE {cond} AND scope IN ({scope_in})"), rusqlite::params_from_iter(binds.iter()), |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as f64;
        let order = if trigram { "ORDER BY rank" } else { "" };
        let sql = format!(
            "SELECT p.rowid, p.text, p.doc, p.scope, p.loc, d.rel, d.path FROM paras p JOIN docs d ON d.id = p.doc
             WHERE {} AND p.scope IN ({scope_in}) {order} LIMIT {limit}",
            cond.replace("paras MATCH", "p.paras MATCH").replace("text LIKE", "p.text LIKE")
        );
        let hits = conn
            .prepare(&sql)
            .and_then(|mut stmt| {
                stmt.query_map(rusqlite::params_from_iter(binds.iter()), |r| {
                    Ok(Hit {
                        id: r.get(0)?,
                        text: r.get(1)?,
                        doc: r.get(2)?,
                        scope: r.get(3)?,
                        loc: r.get(4)?,
                        rel: r.get(5)?,
                        path: r.get(6)?,
                        score: 0.0,
                    })
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default();
        (hits, df)
    }

    pub fn para(&self, rowid: i64) -> Option<Hit> {
        let conn = self.conn().ok()?;
        conn.query_row(
            "SELECT p.rowid, p.text, p.doc, p.scope, p.loc, d.rel, d.path FROM paras p JOIN docs d ON d.id = p.doc WHERE p.rowid = ?1",
            [rowid],
            |r| Ok(Hit { id: r.get(0)?, text: r.get(1)?, doc: r.get(2)?, scope: r.get(3)?, loc: r.get(4)?, rel: r.get(5)?, path: r.get(6)?, score: 0.0 }),
        )
        .optional()
        .ok()?
    }

    // ---------- questions ----------

    pub fn put_question(&self, id: &str, question: &str, data: &Value) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO questions (id, question, data, at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (id) DO UPDATE SET data = excluded.data",
            params![id, question, data.to_string(), now()],
        )
        .map(|_| ())
        .map_err(err)
    }

    pub fn questions(&self, limit: usize) -> Vec<Value> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare(&format!("SELECT data FROM questions ORDER BY at DESC, rowid DESC LIMIT {limit}")) else { return vec![] };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().filter_map(|s| serde_json::from_str(&s).ok()).collect())
            .unwrap_or_default()
    }

    pub fn question(&self, id: &str) -> Option<Value> {
        let conn = self.conn().ok()?;
        let s: String = conn.query_row("SELECT data FROM questions WHERE id = ?1", [id], |r| r.get(0)).ok()?;
        serde_json::from_str(&s).ok()
    }

    // ---------- FAQ and scripts ----------

    pub fn kms_items(&self) -> Vec<KmsItem> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare("SELECT data FROM kms_items ORDER BY pos") else { return vec![] };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().filter_map(|s| serde_json::from_str(&s).ok()).collect())
            .unwrap_or_default()
    }

    pub fn kms_item(&self, id: &str) -> Option<KmsItem> {
        let conn = self.conn().ok()?;
        let s: String = conn.query_row("SELECT data FROM kms_items WHERE id = ?1", [id], |r| r.get(0)).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn put_kms(&self, item: &KmsItem) -> Result<(), String> {
        let conn = self.conn()?;
        let text = serde_json::to_string(item).map_err(err)?;
        conn.execute(
            "INSERT INTO kms_items (id, pos, data) VALUES (?1, (SELECT coalesce(max(pos), 0) + 1 FROM kms_items), ?2)
             ON CONFLICT (id) DO UPDATE SET data = excluded.data",
            params![item.id, text],
        )
        .map(|_| ())
        .map_err(err)
    }

    pub fn delete_kms(&self, id: &str) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute("DELETE FROM kms_items WHERE id = ?1", [id]).map(|_| ()).map_err(err)
    }

    // ---------- key and value ----------

    pub fn kv_get(&self, key: &str) -> Option<Value> {
        let conn = self.conn().ok()?;
        let s: String = conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0)).optional().ok()??;
        serde_json::from_str(&s).ok()
    }

    pub fn kv_put(&self, key: &str, value: &Value) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value.to_string()],
        )
        .map(|_| ())
        .map_err(err)
    }

    pub fn kv_delete(&self, key: &str) {
        if let Ok(conn) = self.conn() {
            let _ = conn.execute("DELETE FROM kv WHERE key = ?1", [key]);
        }
    }

    /// Snapshot for the MCP server, which runs without the app.
    pub fn save_settings(&self, settings: &Value) {
        let _ = self.kv_put("settings", settings);
        let _ = crate::util::write_atomic(&self.root.join("settings.json"), settings.to_string().as_bytes());
    }
}
