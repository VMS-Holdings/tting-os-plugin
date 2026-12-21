use crate::alert::model::{Alert, Rule};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone)]
pub struct Store {
    pub db: PathBuf,
}

#[derive(Default)]
pub struct AlertQuery<'a> {
    pub since: Option<&'a str>,
    pub status: Option<&'a str>,
    pub rule: Option<&'a str>,
    pub limit: usize,
}

impl Store {
    pub fn new(db: &Path) -> Self {
        Store {
            db: db.to_path_buf(),
        }
    }

    pub fn conn(&self) -> Result<Connection, String> {
        crate::db::open(&self.db)
    }

    // ---------- rules ----------

    pub fn rules(&self) -> Vec<Rule> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare("SELECT data FROM rules ORDER BY pos, id") else {
            return vec![];
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| {
                rows.flatten()
                    .filter_map(|s| serde_json::from_str(&s).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn rule(&self, id: &str) -> Option<Rule> {
        let conn = self.conn().ok()?;
        let s: String = conn
            .query_row("SELECT data FROM rules WHERE id = ?1", [id], |r| r.get(0))
            .ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn put_rule(&self, rule: &Rule) -> Result<(), String> {
        let conn = self.conn()?;
        let text = serde_json::to_string(rule).map_err(err)?;
        let pos: i64 = conn
            .query_row("SELECT COALESCE(MAX(pos), 0) + 1 FROM rules", [], |r| {
                r.get(0)
            })
            .map_err(err)?;
        conn.execute(
            "INSERT INTO rules (id, pos, data) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            params![rule.id, pos, text],
        )
        .map_err(err)?;
        Ok(())
    }

    pub fn delete_rule(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn()?;
        Ok(conn
            .execute("DELETE FROM rules WHERE id = ?1", [id])
            .map_err(err)?
            > 0)
    }

    // ---------- alerts ----------

    /// Inserts the alert unless the rule already has one for the period. Returns whether it was added.
    pub fn add_alert(&self, a: &Alert) -> Result<bool, String> {
        let conn = self.conn()?;
        let text = serde_json::to_string(a).map_err(err)?;
        let n = conn
            .execute(
                "INSERT OR IGNORE INTO alerts (id, rule, period, at, status, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![a.id, a.rule, a.period, a.at, a.status, text],
            )
            .map_err(err)?;
        Ok(n > 0)
    }

    pub fn put_alert(&self, a: &Alert) -> Result<(), String> {
        let conn = self.conn()?;
        let text = serde_json::to_string(a).map_err(err)?;
        conn.execute(
            "UPDATE alerts SET status = ?2, data = ?3 WHERE id = ?1",
            params![a.id, a.status, text],
        )
        .map_err(err)?;
        Ok(())
    }

    pub fn alert(&self, id: &str) -> Option<Alert> {
        let conn = self.conn().ok()?;
        let s: String = conn
            .query_row("SELECT data FROM alerts WHERE id = ?1", [id], |r| r.get(0))
            .ok()?;
        serde_json::from_str(&s).ok()
    }

    pub fn alert_for(&self, rule: &str, period: &str) -> Option<Alert> {
        let conn = self.conn().ok()?;
        let s: Option<String> = conn
            .query_row(
                "SELECT data FROM alerts WHERE rule = ?1 AND period = ?2",
                [rule, period],
                |r| r.get(0),
            )
            .optional()
            .ok()?;
        s.and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn alerts(&self, q: &AlertQuery) -> Vec<Alert> {
        let Ok(conn) = self.conn() else { return vec![] };
        let sql = "SELECT data FROM alerts WHERE (?1 IS NULL OR at >= ?1) AND (?2 IS NULL OR status = ?2) AND (?3 IS NULL OR rule = ?3) ORDER BY at DESC, id DESC LIMIT ?4";
        let Ok(mut stmt) = conn.prepare(sql) else {
            return vec![];
        };
        let limit = if q.limit == 0 { 200 } else { q.limit } as i64;
        stmt.query_map(params![q.since, q.status, q.rule, limit], |r| {
            r.get::<_, String>(0)
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect()
        })
        .unwrap_or_default()
    }

    /// When the rule last raised an alert that was not run by hand.
    pub fn last_alert_at(&self, rule: &str) -> Option<String> {
        self.alerts(&AlertQuery {
            rule: Some(rule),
            limit: 20,
            ..Default::default()
        })
        .into_iter()
        .find(|a| !a.manual)
        .map(|a| a.at)
    }

    pub fn count(&self, status: Option<&str>) -> i64 {
        let Ok(conn) = self.conn() else { return 0 };
        conn.query_row(
            "SELECT COUNT(*) FROM alerts WHERE (?1 IS NULL OR status = ?1)",
            params![status],
            |r| r.get(0),
        )
        .unwrap_or(0)
    }

    // ---------- kv ----------
}
