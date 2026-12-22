//! The plugin's one SQLite file, shared by every section and the MCP server.
use rusqlite::{Connection, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Numbered like `migrations/NNNN_*.sql`. The app applies them before it starts the plugin; the plugin applies any still missing.
const MIGRATIONS: [&str; 4] = [
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_cx.sql"),
    include_str!("../migrations/0003_cx_tasks.sql"),
    include_str!("../migrations/0004_inbox.sql"),
];

/// `TTING_TASK_MANAGER_PLUGIN_DB` (or `host.db_path`), else `<data>/customer_service.sqlite`.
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
        .unwrap_or_else(|| data.join("customer_service.sqlite"))
}

pub fn open(db: &Path) -> Result<Connection, String> {
    if let Some(dir) = db.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut conn = Connection::open(db).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::from_secs(10))
        .map_err(|e| e.to_string())?;
    migrate(&mut conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// A database as an older release left it, for upgrade tests.
#[cfg(test)]
pub fn open_at(db: &Path, version: usize) -> Connection {
    let conn = Connection::open(db).unwrap();
    for sql in &MIGRATIONS[..version] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", version as i64)
        .unwrap();
    conn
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
