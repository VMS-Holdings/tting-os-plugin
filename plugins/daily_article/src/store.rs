use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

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

pub struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn new(root: &Path) -> Self {
        Store {
            root: root.to_path_buf(),
        }
    }

    fn read<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        fs::read_to_string(self.root.join(name))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn write<T: Serialize>(&self, name: &str, value: &T) -> Result<(), String> {
        write_atomic(
            &self.root.join(name),
            serde_json::to_string_pretty(value)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )
    }

    pub fn sources(&self) -> Vec<Source> {
        self.read("sources.json")
    }

    pub fn save_sources(&self, sources: &[Source]) -> Result<(), String> {
        self.write("sources.json", &sources)
    }

    pub fn seen(&self) -> Vec<String> {
        self.read("seen.json")
    }

    pub fn mark_seen(&self, ids: impl IntoIterator<Item = String>) -> Result<(), String> {
        let mut seen = self.seen();
        let known: BTreeSet<String> = seen.iter().cloned().collect();
        seen.extend(ids.into_iter().filter(|id| !known.contains(id)));
        let skip = seen.len().saturating_sub(SEEN_MAX);
        self.write("seen.json", &seen[skip..].to_vec())
    }

    pub fn state(&self) -> State {
        self.read("state.json")
    }

    pub fn save_state(&self, state: &State) -> Result<(), String> {
        self.write("state.json", state)
    }

    pub fn item_dir(&self, id: &str) -> PathBuf {
        self.root.join("items").join(id)
    }

    pub fn item(&self, id: &str) -> Option<Item> {
        if !valid_id(id) {
            return None;
        }
        let text = fs::read_to_string(self.item_dir(id).join("item.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save_item(&self, item: &Item) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(item).map_err(|e| e.to_string())?;
        write_atomic(&self.item_dir(&item.id).join("item.json"), &bytes)
    }

    pub fn items(&self) -> Vec<Item> {
        let Ok(dirs) = fs::read_dir(self.root.join("items")) else {
            return vec![];
        };
        let mut items: Vec<Item> = dirs
            .flatten()
            .filter_map(|d| self.item(&d.file_name().to_string_lossy()))
            .collect();
        items.sort_by(|a, b| {
            b.fetched_at
                .cmp(&a.fetched_at)
                .then(b.published_at.cmp(&a.published_at))
        });
        items
    }

    pub fn delete_item(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("invalid id".into());
        }
        let dir = self.item_dir(id);
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(|e| e.to_string())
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

    #[test]
    fn purge_keeps_saved_and_recent_items() {
        let store = Store::new(&temp());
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
    fn seen_list_keeps_the_newest() {
        let store = Store::new(&temp());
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
}
