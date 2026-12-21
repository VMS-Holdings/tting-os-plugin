//! The plugin's own SQLite file: dashboards, saved record views, Today pins, export records and a key-value table.
use rusqlite::{Connection, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Copy)]
pub enum Docs {
    Dashboards,
    Views,
}

impl Docs {
    fn table(self) -> &'static str {
        match self {
            Docs::Dashboards => "dashboards",
            Docs::Views => "views",
        }
    }
}

#[derive(Clone)]
pub struct Store {
    pub db: PathBuf,
}

impl Store {
    pub fn new(_data: &Path, db: &Path) -> Self {
        Store {
            db: db.to_path_buf(),
        }
    }

    pub fn conn(&self) -> Result<Connection, String> {
        crate::db::open(&self.db)
    }

    pub fn list<T: DeserializeOwned>(&self, docs: Docs) -> Vec<T> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare(&format!(
            "SELECT data FROM {} ORDER BY pos, id",
            docs.table()
        )) else {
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

    pub fn get<T: DeserializeOwned>(&self, docs: Docs, id: &str) -> Option<T> {
        let conn = self.conn().ok()?;
        let s: String = conn
            .query_row(
                &format!("SELECT data FROM {} WHERE id = ?1", docs.table()),
                [id],
                |r| r.get(0),
            )
            .ok()?;
        serde_json::from_str(&s).ok()
    }

    /// Inserts at the end, or replaces in place.
    pub fn put<T: Serialize>(&self, docs: Docs, id: &str, doc: &T) -> Result<(), String> {
        let text = serde_json::to_string(doc).map_err(err)?;
        let t = docs.table();
        self.conn()?
            .execute(
                &format!(
                    "INSERT INTO {t} (id, pos, data) VALUES (?1, (SELECT coalesce(max(pos), 0) + 1 FROM {t}), ?2)
                     ON CONFLICT (id) DO UPDATE SET data = excluded.data"
                ),
                params![id, text],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Inserts only while the table is empty, in one statement: screens that open together make one document.
    pub fn put_first<T: Serialize>(&self, docs: Docs, id: &str, doc: &T) -> Result<(), String> {
        let text = serde_json::to_string(doc).map_err(err)?;
        let t = docs.table();
        self.conn()?
            .execute(
                &format!("INSERT INTO {t} (id, pos, data) SELECT ?1, 1, ?2 WHERE NOT EXISTS (SELECT 1 FROM {t})"),
                params![id, text],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Inserts right after `after` (a duplicate sits next to its original).
    pub fn put_after<T: Serialize>(
        &self,
        docs: Docs,
        id: &str,
        doc: &T,
        after: &str,
    ) -> Result<(), String> {
        let text = serde_json::to_string(doc).map_err(err)?;
        let t = docs.table();
        let conn = self.conn()?;
        let pos: Option<i64> = conn
            .query_row(
                &format!("SELECT pos FROM {t} WHERE id = ?1"),
                [after],
                |r| r.get(0),
            )
            .ok();
        let Some(pos) = pos else {
            return self.put(docs, id, doc);
        };
        conn.execute(
            &format!("UPDATE {t} SET pos = pos + 1 WHERE pos > ?1"),
            [pos],
        )
        .map_err(err)?;
        conn.execute(
            &format!("INSERT INTO {t} (id, pos, data) VALUES (?1, ?2, ?3)"),
            params![id, pos + 1, text],
        )
        .map_err(err)?;
        Ok(())
    }

    pub fn delete(&self, docs: Docs, id: &str) -> Result<(), String> {
        self.conn()?
            .execute(&format!("DELETE FROM {} WHERE id = ?1", docs.table()), [id])
            .map(|_| ())
            .map_err(err)
    }

    pub fn pins(&self) -> Vec<String> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare("SELECT metric FROM pins ORDER BY pos") else {
            return vec![];
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|r| r.flatten().collect())
            .unwrap_or_default()
    }

    pub fn set_pin(&self, metric: &str, on: bool) -> Result<(), String> {
        let conn = self.conn()?;
        if on {
            conn.execute("INSERT OR IGNORE INTO pins (metric, pos) VALUES (?1, (SELECT coalesce(max(pos), 0) + 1 FROM pins))", [metric])
        } else {
            conn.execute("DELETE FROM pins WHERE metric = ?1", [metric])
        }
        .map(|_| ())
        .map_err(err)
    }

    pub fn export_start(&self, id: &str, name: &str, kind: &str) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO exports (id, at, name, kind, status, progress) VALUES (?1, ?2, ?3, ?4, 'running', 0)",
                params![id, crate::util::now(), name, kind],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn export_progress(&self, id: &str, progress: i64) {
        if let Ok(c) = self.conn() {
            let _ = c.execute(
                "UPDATE exports SET progress = ?2 WHERE id = ?1",
                params![id, progress],
            );
        }
    }

    pub fn export_finish(&self, id: &str, result: Result<&Path, &str>) {
        if let Ok(c) = self.conn() {
            let _ = match result {
                Ok(p) => c.execute(
                    "UPDATE exports SET status = 'done', progress = 100, path = ?2 WHERE id = ?1",
                    params![id, p.to_string_lossy()],
                ),
                Err(e) => c.execute(
                    "UPDATE exports SET status = 'failed', error = ?2 WHERE id = ?1",
                    params![id, e],
                ),
            };
        }
    }

    /// Exports still marked running when the plugin starts were cut off by the app closing.
    pub fn exports_interrupted(&self) {
        if let Ok(c) = self.conn() {
            let _ = c.execute("UPDATE exports SET status = 'failed', error = 'error.interrupted' WHERE status = 'running'", []);
        }
    }

    pub fn exports(&self, limit: i64) -> Vec<Value> {
        let Ok(conn) = self.conn() else { return vec![] };
        let Ok(mut stmt) = conn.prepare("SELECT id, at, name, kind, status, progress, path, error FROM exports ORDER BY at DESC, rowid DESC LIMIT ?1") else {
            return vec![];
        };
        stmt.query_map([limit], |r| {
            Ok(json!({ "id": r.get::<_, String>(0)?, "at": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "kind": r.get::<_, String>(3)?,
                "status": r.get::<_, String>(4)?, "progress": r.get::<_, i64>(5)?, "path": r.get::<_, Option<String>>(6)?, "error": r.get::<_, Option<String>>(7)? }))
        })
        .map(|r| r.flatten().collect())
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn keeps_documents_pins_and_exports() {
        let dir = std::env::temp_dir().join(format!(
            "customer_service_board_store-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let s = Store::new(&dir, &dir.join("t.sqlite"));
        std::thread::scope(|all| {
            for _ in 0..8 {
                all.spawn(|| {
                    s.put_first(
                        Docs::Dashboards,
                        &crate::util::new_id(),
                        &json!({ "id": "a" }),
                    )
                    .unwrap()
                });
            }
        });
        assert_eq!(s.list::<Value>(Docs::Dashboards).len(), 1);
        s.conn()
            .unwrap()
            .execute("DELETE FROM dashboards", [])
            .unwrap();
        s.put(Docs::Dashboards, "a", &json!({ "id": "a" })).unwrap();
        s.put(Docs::Dashboards, "b", &json!({ "id": "b" })).unwrap();
        s.put_after(Docs::Dashboards, "c", &json!({ "id": "c" }), "a")
            .unwrap();
        let ids: Vec<String> = s
            .list::<Value>(Docs::Dashboards)
            .iter()
            .map(|d| d["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, ["a", "c", "b"]);
        s.set_pin("m1", true).unwrap();
        s.set_pin("m2", true).unwrap();
        s.set_pin("m1", true).unwrap();
        s.set_pin("m2", false).unwrap();
        assert_eq!(s.pins(), ["m1"]);
        s.export_start("e1", "CS", "csv").unwrap();
        s.export_progress("e1", 40);
        assert_eq!(s.exports(5)[0]["progress"], 40);
        s.exports_interrupted();
        assert_eq!(s.exports(5)[0]["status"], "failed");
        fs::remove_dir_all(&dir).unwrap();
    }
}
