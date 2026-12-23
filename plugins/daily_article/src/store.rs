use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SEEN_MAX: usize = 5000;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Source {
    pub id: String,
    pub url: String,
    pub kind: String,
    pub feed_url: Option<String>,
    pub title: String,
    pub added_at: String,
    pub checked_at: Option<String>,
    pub error: Option<String>,
    /// Date of the newest post seen in the feed.
    #[serde(default)]
    pub latest_at: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DiagramItem {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub side: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Diagram {
    pub kind: String,
    #[serde(default)]
    pub heading: String,
    #[serde(default)]
    pub left: String,
    #[serde(default)]
    pub right: String,
    #[serde(default)]
    pub items: Vec<DiagramItem>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Scene {
    pub narration: String,
    pub diagram: Diagram,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Item {
    pub id: String,
    pub source_id: String,
    pub url: String,
    pub site: String,
    pub original_title: String,
    pub published_at: Option<String>,
    pub fetched_at: String,
    pub status: String,
    pub error: Option<String>,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: Vec<String>,
    #[serde(default)]
    pub article: String,
    #[serde(default)]
    pub scenes: Vec<Scene>,
    #[serde(default)]
    pub voiced: bool,
    pub saved_at: Option<String>,
    pub saved_path: Option<String>,
    pub video_path: Option<String>,
}

impl Item {
    pub fn total_ms(&self) -> u64 {
        self.scenes.iter().map(|s| s.duration_ms).sum()
    }

    pub fn display_title(&self) -> &str {
        if self.title.is_empty() {
            &self.original_title
        } else {
            &self.title
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct State {
    pub last_run_date: Option<String>,
}

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

pub fn url_id(url: &str) -> String {
    let normalized = url
        .trim()
        .split('#')
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let digest = Sha256::digest(normalized.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Schema changes, numbered like `migrations/NNNN_*.sql`. The app applies them before it starts the plugin;
/// the plugin applies any still missing so it also runs on its own (tests, older hosts).
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/0001_init.sql")];
const MIGRATED_SUFFIX: &str = "migrated";

/// The plugin's own SQLite file: `TTING_TASK_MANAGER_PLUGIN_DB` (or `host.db_path`), else `<data>/daily_article.sqlite`.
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
        .unwrap_or_else(|| data.join("daily_article.sqlite"))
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

/// Renames a JSON file the plugin used before SQLite to `<name>.migrated`.
fn retire(path: &Path) {
    let mut to = path.as_os_str().to_owned();
    to.push(format!(".{MIGRATED_SUFFIX}"));
    let _ = fs::rename(path, to);
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

pub struct Store {
    pub root: PathBuf,
    pub db: PathBuf,
}

impl Store {
    pub fn new(root: &Path, db: &Path) -> Self {
        Store {
            root: root.to_path_buf(),
            db: db.to_path_buf(),
        }
    }

    fn conn(&self) -> Result<Connection, String> {
        if let Some(dir) = self.db.parent() {
            fs::create_dir_all(dir).map_err(err)?;
        }
        let mut conn = Connection::open(&self.db).map_err(err)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(err)?;
        migrate(&mut conn).map_err(err)?;
        Ok(conn)
    }

    fn get<T: DeserializeOwned + Default>(&self, key: &str) -> T {
        self.conn()
            .ok()
            .and_then(|c| {
                c.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| {
                    r.get::<_, String>(0)
                })
                .ok()
            })
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn put<T: Serialize>(&self, key: &str, value: &T) -> Result<(), String> {
        let text = serde_json::to_string(value).map_err(err)?;
        self.conn()?
            .execute(
                "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, text],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Moves the JSON files of 0.1.x (`sources.json`, `seen.json`, `state.json`, `settings.json`,
    /// `items/<id>/item.json`) into SQLite once, then renames each to `<name>.migrated`.
    /// Returns how many items were imported.
    pub fn import_json_files(&self) -> Result<usize, String> {
        let files =
            ["sources.json", "seen.json", "state.json", "settings.json"].map(|n| self.root.join(n));
        let item_files: Vec<PathBuf> = fs::read_dir(self.root.join("items"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|d| d.path().join("item.json"))
            .filter(|p| p.is_file())
            .collect();
        if !files.iter().any(|p| p.is_file()) && item_files.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        let done: bool = tx
            .query_row("SELECT 1 FROM kv WHERE key = 'json_imported'", [], |_| {
                Ok(())
            })
            .is_ok();
        let mut imported = 0;
        if !done {
            if let Some(sources) = read_json::<Vec<Source>>(&files[0]) {
                for (pos, s) in sources.iter().enumerate() {
                    tx.execute(
                        "INSERT OR IGNORE INTO sources (id, pos, data) VALUES (?1, ?2, ?3)",
                        params![s.id, pos as i64, serde_json::to_string(s).map_err(err)?],
                    )
                    .map_err(err)?;
                }
            }
            for id in read_json::<Vec<String>>(&files[1]).unwrap_or_default() {
                tx.execute("INSERT OR IGNORE INTO seen (id) VALUES (?1)", [id])
                    .map_err(err)?;
            }
            for (key, file) in [("state", &files[2]), ("settings", &files[3])] {
                if let Some(v) = read_json::<serde_json::Value>(file) {
                    tx.execute(
                        "INSERT OR IGNORE INTO kv (key, value) VALUES (?1, ?2)",
                        params![key, v.to_string()],
                    )
                    .map_err(err)?;
                }
            }
            for file in &item_files {
                if let Some(item) = read_json::<Item>(file).filter(|i| valid_id(&i.id)) {
                    imported += insert_item(&tx, &item, true)?;
                }
            }
            tx.execute(
                "INSERT INTO kv (key, value) VALUES ('json_imported', ?1)",
                [now()],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        files
            .iter()
            .chain(&item_files)
            .filter(|p| p.is_file())
            .for_each(|p| retire(p));
        Ok(imported)
    }

    pub fn sources(&self) -> Vec<Source> {
        let Ok(conn) = self.conn() else {
            return vec![];
        };
        let Ok(mut stmt) = conn.prepare("SELECT data FROM sources ORDER BY pos, id") else {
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

    pub fn save_sources(&self, sources: &[Source]) -> Result<(), String> {
        let mut conn = self.conn()?;
        let tx = conn.transaction().map_err(err)?;
        tx.execute("DELETE FROM sources", []).map_err(err)?;
        for (pos, s) in sources.iter().enumerate() {
            tx.execute(
                "INSERT OR REPLACE INTO sources (id, pos, data) VALUES (?1, ?2, ?3)",
                params![s.id, pos as i64, serde_json::to_string(s).map_err(err)?],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)
    }

    pub fn seen(&self) -> Vec<String> {
        let Ok(conn) = self.conn() else {
            return vec![];
        };
        let Ok(mut stmt) = conn.prepare("SELECT id FROM seen ORDER BY seq") else {
            return vec![];
        };
        stmt.query_map([], |r| r.get(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn mark_seen(&self, ids: impl IntoIterator<Item = String>) -> Result<(), String> {
        let mut conn = self.conn()?;
        let tx = conn.transaction().map_err(err)?;
        for id in ids {
            tx.execute("INSERT OR IGNORE INTO seen (id) VALUES (?1)", [id])
                .map_err(err)?;
        }
        tx.execute(
            "DELETE FROM seen WHERE seq NOT IN (SELECT seq FROM seen ORDER BY seq DESC LIMIT ?1)",
            [SEEN_MAX as i64],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    pub fn state(&self) -> State {
        self.get("state")
    }

    pub fn save_state(&self, state: &State) -> Result<(), String> {
        self.put("state", state)
    }

    /// What the person last typed into "find blogs".
    pub fn interests(&self) -> String {
        self.get("interests")
    }

    pub fn save_interests(&self, text: &str) -> Result<(), String> {
        self.put("interests", &text)
    }

    /// The last search for blogs: what was found and checked, until the person closes it.
    pub fn research(&self) -> Option<crate::discover::Research> {
        self.get("research")
    }

    pub fn save_research(
        &self,
        research: Option<&crate::discover::Research>,
    ) -> Result<(), String> {
        self.put("research", &research)
    }

    /// Snapshot of `{ config, lang, vaults }` for the MCP server, which runs without the app.
    pub fn save_settings(&self, settings: &serde_json::Value) -> Result<(), String> {
        self.put("settings", settings)
    }

    #[cfg(test)]
    pub fn settings(&self) -> serde_json::Value {
        self.get("settings")
    }

    /// Folder for the item's binary files (source text, scene audio, frames). The item itself is in SQLite.
    pub fn item_dir(&self, id: &str) -> PathBuf {
        self.root.join("items").join(id)
    }

    pub fn item(&self, id: &str) -> Option<Item> {
        if !valid_id(id) {
            return None;
        }
        let text: String = self
            .conn()
            .ok()?
            .query_row("SELECT data FROM items WHERE id = ?1", [id], |r| r.get(0))
            .ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save_item(&self, item: &Item) -> Result<(), String> {
        if !valid_id(&item.id) {
            return Err("invalid id".into());
        }
        fs::create_dir_all(self.item_dir(&item.id)).map_err(err)?;
        insert_item(&self.conn()?, item, false).map(|_| ())
    }

    pub fn items(&self) -> Vec<Item> {
        let Ok(conn) = self.conn() else {
            return vec![];
        };
        let Ok(mut stmt) =
            conn.prepare("SELECT data FROM items ORDER BY fetched_at DESC, published_at DESC")
        else {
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

    pub fn delete_item(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("invalid id".into());
        }
        self.conn()?
            .execute("DELETE FROM items WHERE id = ?1", [id])
            .map_err(err)?;
        let dir = self.item_dir(id);
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(err)
        } else {
            Ok(())
        }
    }

    /// Removes unsaved items fetched more than `days` ago; returns how many were removed.
    pub fn purge(&self, days: i64, now: DateTime<Utc>) -> usize {
        let mut removed = 0;
        for item in self.items() {
            let expired = item.saved_at.is_none()
                && parse_time(&item.fetched_at)
                    .is_some_and(|t| t + chrono::Duration::days(days) < now);
            if expired && self.delete_item(&item.id).is_ok() {
                removed += 1;
            }
        }
        removed
    }
}

/// Writes one item row; `keep` leaves an existing row alone. Returns 1 when a row was written.
fn insert_item(conn: &Connection, item: &Item, keep: bool) -> Result<usize, String> {
    let verb = if keep {
        "INSERT OR IGNORE"
    } else {
        "INSERT OR REPLACE"
    };
    conn.execute(
        &format!(
            "{verb} INTO items (id, status, fetched_at, published_at, saved_at, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
        ),
        params![
            item.id,
            item.status,
            item.fetched_at,
            item.published_at,
            item.saved_at,
            serde_json::to_string(item).map_err(err)?
        ],
    )
    .map_err(err)
}

pub fn expires_in_days(item: &Item, retention_days: i64, now: DateTime<Utc>) -> Option<i64> {
    if item.saved_at.is_some() {
        return None;
    }
    let fetched = parse_time(&item.fetched_at)?;
    let left = fetched + chrono::Duration::days(retention_days) - now;
    Some((left.num_hours() as f64 / 24.0).ceil().max(0.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "daily-article-{}",
            url_id(&format!("{:?}", std::time::Instant::now()))
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn item(id: &str, fetched: &str, saved: bool) -> Item {
        Item {
            id: id.into(),
            fetched_at: fetched.into(),
            status: "ready".into(),
            saved_at: saved.then(|| fetched.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn ids_are_stable_and_ignore_fragments() {
        assert_eq!(
            url_id("https://a.dev/post/#top"),
            url_id("https://a.dev/post")
        );
        assert!(valid_id(&url_id("https://a.dev/post")));
        assert!(!valid_id("../etc/passwd0000"));
    }

    fn store_at(dir: &Path) -> Store {
        Store::new(dir, &dir.join("daily_article.sqlite"))
    }

    #[test]
    fn purge_keeps_saved_and_recent_items() {
        let store = store_at(&temp());
        let now = parse_time("2026-12-14T00:00:00Z").unwrap();
        store
            .save_item(&item("aaaaaaaaaaaaaaaa", "2026-08-01T00:00:00Z", false))
            .unwrap();
        store
            .save_item(&item("bbbbbbbbbbbbbbbb", "2026-08-01T00:00:00Z", true))
            .unwrap();
        store
            .save_item(&item("cccccccccccccccc", "2026-12-01T00:00:00Z", false))
            .unwrap();
        assert_eq!(store.purge(90, now), 1);
        let left: Vec<String> = store.items().into_iter().map(|i| i.id).collect();
        assert_eq!(left, ["cccccccccccccccc", "bbbbbbbbbbbbbbbb"]);
        assert_eq!(
            expires_in_days(&store.item("cccccccccccccccc").unwrap(), 90, now),
            Some(77)
        );
        assert_eq!(
            expires_in_days(&store.item("bbbbbbbbbbbbbbbb").unwrap(), 90, now),
            None
        );
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn interests_and_the_last_search_are_kept_until_cleared() {
        let dir = temp();
        let store = store_at(&dir);
        assert_eq!(store.interests(), "");
        assert!(store.research().is_none());
        store.save_interests("AI agents, new papers").unwrap();
        let research = crate::discover::Research {
            interests: "AI agents, new papers".into(),
            status: "done".into(),
            dropped: 3,
            ..Default::default()
        };
        store.save_research(Some(&research)).unwrap();
        assert_eq!(store.interests(), "AI agents, new papers");
        assert_eq!(store.research(), Some(research));
        store.save_research(None).unwrap();
        assert!(store.research().is_none());
        assert_eq!(store.interests(), "AI agents, new papers");
        // A source saved before `latest_at` existed still reads.
        let old: Source = serde_json::from_str(
            r#"{"id":"a","url":"https://a.dev","kind":"blog","feed_url":null,"title":"A","added_at":"x","checked_at":null,"error":null}"#,
        )
        .unwrap();
        assert!(old.latest_at.is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn seen_list_keeps_the_newest() {
        let store = store_at(&temp());
        store
            .mark_seen((0..SEEN_MAX + 10).map(|i| format!("{i}")))
            .unwrap();
        store
            .mark_seen(["0".to_string(), "new".to_string()])
            .unwrap();
        let seen = store.seen();
        assert_eq!(seen.len(), SEEN_MAX);
        assert_eq!(seen.last().unwrap(), "new");
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn json_files_move_into_sqlite_once() {
        let dir = temp();
        let write = |rel: &str, v: serde_json::Value| {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, v.to_string()).unwrap();
        };
        write(
            "sources.json",
            serde_json::json!([
                { "id": "b", "url": "https://b.dev", "kind": "blog", "feed_url": null, "title": "B", "added_at": "2026-12-01T00:00:00Z", "checked_at": null, "error": null },
                { "id": "a", "url": "https://a.dev", "kind": "page", "feed_url": null, "title": "A", "added_at": "2026-12-02T00:00:00Z", "checked_at": null, "error": null }
            ]),
        );
        write("seen.json", serde_json::json!(["x", "y"]));
        write(
            "state.json",
            serde_json::json!({ "last_run_date": "2026-12-13" }),
        );
        write("settings.json", serde_json::json!({ "lang": "ko" }));
        let saved = item("aaaaaaaaaaaaaaaa", "2026-12-10T00:00:00Z", true);
        write(
            "items/aaaaaaaaaaaaaaaa/item.json",
            serde_json::to_value(&saved).unwrap(),
        );
        fs::write(dir.join("items/aaaaaaaaaaaaaaaa/scene-0.mp3"), b"mp3").unwrap();

        let store = store_at(&dir);
        assert_eq!(store.import_json_files().unwrap(), 1);
        let ids: Vec<String> = store.sources().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["b", "a"]);
        assert_eq!(store.seen(), ["x", "y"]);
        assert_eq!(store.state().last_run_date.as_deref(), Some("2026-12-13"));
        assert_eq!(store.settings()["lang"], "ko");
        let got = store.item("aaaaaaaaaaaaaaaa").unwrap();
        assert_eq!(got.saved_at, saved.saved_at);
        for f in [
            "sources.json",
            "seen.json",
            "state.json",
            "settings.json",
            "items/aaaaaaaaaaaaaaaa/item.json",
        ] {
            assert!(!dir.join(f).exists(), "{f} left behind");
            assert!(
                dir.join(format!("{f}.migrated")).is_file(),
                "{f}.migrated missing"
            );
        }
        assert!(dir.join("items/aaaaaaaaaaaaaaaa/scene-0.mp3").is_file());

        // A second run, or a stray file reappearing, imports nothing again.
        write("seen.json", serde_json::json!(["z"]));
        assert_eq!(store.import_json_files().unwrap(), 0);
        assert_eq!(store.seen(), ["x", "y"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
