use crate::docs::answer;
use crate::docs::index;
use crate::docs::kms;
use crate::docs::model::*;
use crate::docs::search;
use crate::docs::store::Store;
use crate::link::Link;
use crate::rpc::{NOT_FOUND, Rpc, lock, s, user};
use crate::util::{clip, new_id, now};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const METHODS: [&str; 21] = [
    "overview",
    "scopes",
    "add_scope",
    "remove_scope",
    "set_scope",
    "vault_folders",
    "reindex",
    "ask",
    "questions",
    "question",
    "search",
    "set_option",
    "kms_sources",
    "kms_generate",
    "kms_items",
    "kms_update",
    "kms_save",
    "kms_delete",
    "kms_regenerate",
    "passage",
    "kms_to_task",
];
pub const TOP: usize = 12;
const SCAN_EVERY: Duration = Duration::from_secs(300);

#[derive(Clone, Default)]
pub struct Env {
    pub dir: PathBuf,
    pub data: PathBuf,
    pub db: PathBuf,
    pub lang: String,
    pub config: Value,
    pub vaults: HashMap<String, PathBuf>,
}

#[derive(Default)]
pub struct Job {
    pub running: bool,
    pub again: bool,
    pub done: usize,
    pub total: usize,
}

#[derive(Default)]
pub struct KmsJob {
    pub running: bool,
    pub error: Option<String>,
    pub object: Option<String>,
}

pub struct App {
    pub host: Link,
    env: RwLock<Env>,
    job: Mutex<Job>,
    pub kms: Mutex<KmsJob>,
    last_scan: Mutex<Option<Instant>>,
}

impl App {
    pub fn new(host: Link) -> Self {
        App {
            host,
            env: RwLock::new(Env::default()),
            job: Mutex::new(Job::default()),
            kms: Mutex::new(KmsJob::default()),
            last_scan: Mutex::new(None),
        }
    }

    pub fn env(&self) -> Env {
        self.env.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn store(&self) -> Store {
        let env = self.env();
        Store::new(&env.db)
    }

    pub fn model(&self) -> String {
        self.env().config["model"]
            .as_str()
            .unwrap_or("auto")
            .to_string()
    }

    pub fn lang(&self) -> String {
        self.env().lang
    }

    fn cfg_bool(&self, key: &str, default: bool) -> bool {
        self.env().config[key].as_bool().unwrap_or(default)
    }

    /// The screen switch wins over the setting until the setting itself changes.
    fn use_knowledge(&self) -> bool {
        self.store()
            .kv_get("use_knowledge")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| self.cfg_bool("use_app_knowledge", false))
    }

    fn snapshot(&self) {
        let env = self.env();
        let vaults: Map<String, Value> = env
            .vaults
            .iter()
            .map(|(k, v)| (k.clone(), json!(v.to_string_lossy())))
            .collect();
        let settings = json!({ "config": env.config, "lang": env.lang, "vaults": vaults, "written_at": now() });
        Store::new(&env.db).save_settings(&settings);
    }

    fn set_vaults(env: &mut Env, v: &Value) {
        if let Some(map) = v.as_object() {
            env.vaults = map
                .iter()
                .filter_map(|(k, p)| p.as_str().map(|p| (k.clone(), PathBuf::from(p))))
                .collect();
        }
    }

    pub fn handle(self: &Arc<Self>, method: &str, p: &Value) -> Rpc {
        match method {
            "activate" => self.activate(&p["host"]),
            "call" => self.call(p["method"].as_str().unwrap_or_default(), &p["args"]),
            "tick" => {
                self.tick();
                Ok(Value::Null)
            }
            "config_changed" => {
                let before = self.env().config["use_app_knowledge"].clone();
                {
                    let mut env = self.env.write().unwrap_or_else(|e| e.into_inner());
                    env.config = p["config"].clone();
                    Self::set_vaults(&mut env, &p["vaults"]);
                }
                if p["config"]["use_app_knowledge"] != before {
                    self.store().kv_delete("use_knowledge");
                }
                self.snapshot();
                Ok(Value::Null)
            }
            "lang_changed" => {
                self.env.write().unwrap_or_else(|e| e.into_inner()).lang =
                    p["lang"].as_str().unwrap_or("en").to_string();
                self.snapshot();
                Ok(Value::Null)
            }
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    fn activate(self: &Arc<Self>, h: &Value) -> Rpc {
        {
            let mut env = self.env.write().unwrap_or_else(|e| e.into_inner());
            env.dir = h["dir"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or_else(crate::plugin_dir);
            env.data = PathBuf::from(
                h["data_dir"]
                    .as_str()
                    .ok_or((-32602, "host.data_dir is required".to_string()))?,
            );
            env.db = crate::db::db_path(&env.data, h["db_path"].as_str());
            env.lang = h["lang"]
                .as_str()
                .map(String::from)
                .or_else(|| std::env::var("TTING_TASK_MANAGER_LANG").ok())
                .unwrap_or_else(|| "en".into());
            env.config = h["config"].clone();
            Self::set_vaults(&mut env, &h["vaults"]);
        }
        std::fs::create_dir_all(self.env().data).map_err(|e| (-32603, e.to_string()))?;
        self.store()
            .conn()
            .map_err(|e| (-32603, format!("storage: {e}")))?;
        self.snapshot();
        let store = self.store();
        for sc in store
            .scopes()
            .into_iter()
            .filter(|s| s.status == "indexing")
        {
            store.set_scope_status(&sc.id, "pending", None);
        }
        Ok(Value::Null)
    }

    pub fn call(self: &Arc<Self>, method: &str, a: &Value) -> Rpc {
        let id = s(a, "id");
        match method {
            "overview" => Ok(self.overview()),
            "scopes" => Ok(json!({ "scopes": self.scopes_json() })),
            "add_scope" => self.add_scope(a),
            "remove_scope" => self.remove_scope(&id),
            "set_scope" => {
                let store = self.store();
                let mut sc = store.scope(&id).ok_or(user("error.no_scope"))?;
                sc.enabled = a["enabled"].as_bool().unwrap_or(sc.enabled);
                store.put_scope(&sc).map_err(|e| (-32603, e))?;
                Ok(self.scope_json(&sc))
            }
            "vault_folders" => self.vault_folders(a),
            "reindex" => {
                let only = Some(id).filter(|i| !i.is_empty());
                let started = self.start_index(only, a["all"].as_bool().unwrap_or(false));
                Ok(json!({ "started": started }))
            }
            "ask" => self.ask(a),
            "questions" => Ok(
                json!({ "questions": self.store().questions(a["limit"].as_u64().unwrap_or(20).min(100) as usize) }),
            ),
            "question" => self.store().question(&id).ok_or(user("error.no_question")),
            "search" => self.search(a),
            "passage" => {
                let rowid = a["id"].as_i64().ok_or(user("error.no_passage"))?;
                self.store()
                    .para(rowid)
                    .map(|h| json!(h))
                    .ok_or(user("error.no_passage"))
            }
            "set_option" => {
                if let Some(v) = a["use_knowledge"].as_bool() {
                    self.store()
                        .kv_put("use_knowledge", &json!(v))
                        .map_err(|e| (-32603, e))?;
                }
                Ok(json!({ "use_knowledge": self.use_knowledge() }))
            }
            "kms_sources" => Ok(kms::sources(self)),
            "kms_generate" => kms::generate(self, a),
            "kms_items" => Ok(kms::items(self)),
            "kms_update" => kms::update(self, &id, a),
            "kms_save" => kms::save(self, a),
            "kms_delete" => {
                self.store().delete_kms(&id).map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            "kms_regenerate" => kms::regenerate(self, &id),
            "kms_to_task" => kms::to_task(self, &id),
            _ => Err((NOT_FOUND, format!("unknown method: {method}"))),
        }
    }

    // ---------- scopes ----------

    fn scope_json(&self, sc: &Scope) -> Value {
        let docs = self.store().docs(&sc.id);
        let files = docs.iter().filter(|d| d.status == "ok").count();
        let file_name = sc
            .path
            .as_deref()
            .and_then(|p| Path::new(p).file_name())
            .map(|n| n.to_string_lossy().to_string());
        json!({
            "id": sc.id, "kind": sc.kind, "name": sc.name, "vault": sc.vault, "folder": sc.folder, "file_name": file_name,
            "enabled": sc.enabled, "status": sc.status, "error": sc.error, "files": files,
            "errors": docs.iter().filter(|d| d.status == "error").count(), "empty": docs.iter().filter(|d| d.status == "empty").count(),
            "paras": docs.iter().map(|d| d.paras).sum::<i64>(), "changed": sc.changed, "indexed_at": sc.indexed_at, "added_at": sc.added_at,
        })
    }

    fn scopes_json(&self) -> Vec<Value> {
        self.store()
            .scopes()
            .iter()
            .map(|s| self.scope_json(s))
            .collect()
    }

    pub fn enabled_scopes(&self, given: &Value) -> Vec<String> {
        let all = self.store().scopes();
        match given.as_array() {
            Some(ids) if !ids.is_empty() => {
                let want: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
                all.into_iter()
                    .filter(|s| want.contains(&s.id.as_str()))
                    .map(|s| s.id)
                    .collect()
            }
            _ => all
                .into_iter()
                .filter(|s| s.enabled)
                .map(|s| s.id)
                .collect(),
        }
    }

    fn overview(&self) -> Value {
        let store = self.store();
        let scopes = store.scopes();
        let enabled: Vec<String> = scopes
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.id.clone())
            .collect();
        let (docs, paras) = store.totals(&enabled);
        let job = lock(&self.job);
        let indexed_at = scopes.iter().filter_map(|s| s.indexed_at.clone()).max();
        json!({
            "scopes": scopes.iter().map(|s| self.scope_json(s)).collect::<Vec<_>>(),
            "index": { "docs": docs, "paras": paras, "changed": scopes.iter().map(|s| s.changed).sum::<i64>(), "indexed_at": indexed_at,
                       "running": job.running, "done": job.done, "total": job.total },
            "use_knowledge": self.use_knowledge(),
            "vaults": self.env().vaults.keys().cloned().collect::<Vec<_>>(),
            "questions": store.questions(20),
            "lang": self.lang(),
        })
    }

    fn vault_folders(&self, a: &Value) -> Rpc {
        let env = self.env();
        let mut names: Vec<String> = env.vaults.keys().cloned().collect();
        names.sort();
        let vault = Some(s(a, "vault"))
            .filter(|v| !v.is_empty())
            .or_else(|| names.first().cloned())
            .ok_or(user("error.no_vault"))?;
        let root = env.vaults.get(&vault).ok_or(user("error.no_vault"))?;
        let folders: Vec<Value> = index::folders(root)
            .into_iter()
            .map(|(path, files)| json!({ "path": path, "files": files }))
            .collect();
        Ok(json!({ "vaults": names, "vault": vault, "folders": folders }))
    }

    fn add_scope(self: &Arc<Self>, a: &Value) -> Rpc {
        let store = self.store();
        let env = self.env();
        let kind = s(a, "kind");
        let mut sc = Scope {
            id: new_id(),
            kind: kind.clone(),
            enabled: true,
            status: "pending".into(),
            added_at: now(),
            ..Default::default()
        };
        match kind.as_str() {
            "vault" => {
                let vault = Some(s(a, "vault"))
                    .filter(|v| !v.is_empty())
                    .or_else(|| env.vaults.keys().min().cloned())
                    .ok_or(user("error.no_vault"))?;
                let root = env.vaults.get(&vault).ok_or(user("error.no_vault"))?;
                let folder = index::safe_folder(&s(a, "folder")).ok_or(user("error.bad_folder"))?;
                let folder = folder.to_string_lossy().replace('\\', "/");
                if !root.join(&folder).is_dir() {
                    return Err(user("error.folder_missing"));
                }
                if let Some(found) = store.scopes().into_iter().find(|x| {
                    x.kind == "vault"
                        && x.vault.as_deref() == Some(&vault)
                        && x.folder.as_deref() == Some(&folder)
                }) {
                    return Ok(self.scope_json(&found));
                }
                sc.name = if folder.is_empty() {
                    vault.clone()
                } else {
                    folder.clone()
                };
                sc.vault = Some(vault);
                sc.folder = Some(folder);
            }
            "file" => {
                let path = PathBuf::from(s(a, "path"));
                let inside = path
                    .canonicalize()
                    .ok()
                    .zip(env.data.canonicalize().ok())
                    .is_some_and(|(p, d)| p.starts_with(d));
                if !inside || !path.is_file() {
                    return Err(user("error.file_missing"));
                }
                if !crate::docs::extract::supported(&path) {
                    return Err(user("error.unsupported"));
                }
                let key = path.to_string_lossy().to_string();
                if let Some(found) = store
                    .scopes()
                    .into_iter()
                    .find(|x| x.kind == "file" && x.path.as_deref() == Some(&key))
                {
                    return Ok(self.scope_json(&found));
                }
                sc.name = Some(s(a, "name"))
                    .filter(|n| !n.is_empty())
                    .or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()))
                    .unwrap_or_default();
                sc.path = Some(key);
            }
            _ => return Err(user("error.bad_kind")),
        }
        store.put_scope(&sc).map_err(|e| (-32603, e))?;
        self.start_index(Some(sc.id.clone()), false);
        Ok(self.scope_json(&sc))
    }

    fn remove_scope(&self, id: &str) -> Rpc {
        let store = self.store();
        let sc = store.scope(id).ok_or(user("error.no_scope"))?;
        store.delete_scope(id).map_err(|e| (-32603, e))?;
        // A dropped file is the plugin's own copy under drops/: it goes with its scope.
        if let Some(p) = sc.path.as_deref() {
            let drops = self.env().data.join("drops");
            let path = PathBuf::from(p);
            if path
                .canonicalize()
                .ok()
                .zip(drops.canonicalize().ok())
                .is_some_and(|(p, d)| p.starts_with(d))
            {
                let _ = std::fs::remove_file(&path);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
        }
        Ok(Value::Null)
    }

    // ---------- index ----------

    /// Starts indexing in the background. When one is already running it runs once more after it.
    pub fn start_index(self: &Arc<Self>, only: Option<String>, all: bool) -> bool {
        {
            let mut j = lock(&self.job);
            if j.running {
                j.again = true;
                return false;
            }
            *j = Job {
                running: true,
                ..Default::default()
            };
        }
        let app = self.clone();
        thread::spawn(move || {
            let mut only = only;
            let mut all = all;
            loop {
                app.run_index(only.as_deref(), all);
                let mut j = lock(&app.job);
                if j.again {
                    j.again = false;
                    j.done = 0;
                    j.total = 0;
                    only = None;
                    all = false;
                } else {
                    j.running = false;
                    break;
                }
            }
        });
        true
    }

    pub fn run_index(&self, only: Option<&str>, all: bool) {
        let store = self.store();
        let vaults = self.env().vaults;
        let mut plans = vec![];
        for mut sc in store
            .scopes()
            .into_iter()
            .filter(|s| only.is_none_or(|o| o == s.id))
        {
            if all {
                for d in store.docs(&sc.id) {
                    let _ = store.delete_doc(d.id);
                }
            }
            match index::plan(&store, &sc, &vaults) {
                Ok(p) => {
                    sc.changed = p.count();
                    sc.scanned_at = Some(now());
                    sc.status = "indexing".into();
                    sc.error = None;
                    let _ = store.put_scope(&sc);
                    plans.push((sc, p));
                }
                Err(e) => {
                    sc.status = "error".into();
                    sc.error = Some(e);
                    sc.changed = 0;
                    let _ = store.put_scope(&sc);
                }
            }
        }
        lock(&self.job).total = plans
            .iter()
            .map(|(_, p)| p.changes.len() + p.removed.len())
            .sum();
        for (mut sc, p) in plans {
            for id in &p.removed {
                let _ = store.delete_doc(*id);
                lock(&self.job).done += 1;
            }
            let mut last = "ok".to_string();
            let mut left = p.count();
            for c in &p.changes {
                last = index::index_file(&store, &sc, c);
                if c.changed {
                    left -= 1;
                    store.set_scope_status(&sc.id, "indexing", None);
                    if let Ok(conn) = store.conn() {
                        let _ = conn.execute(
                            "UPDATE scopes SET changed = ?2 WHERE id = ?1",
                            rusqlite::params![sc.id, left.max(0)],
                        );
                    }
                }
                lock(&self.job).done += 1;
            }
            // A file scope shows its file's state; a folder is done even when some of its files had no text.
            let Some(mut fresh) = store.scope(&sc.id) else {
                continue;
            };
            if sc.kind == "file" {
                let doc = store.docs(&sc.id).into_iter().next();
                fresh.status = doc.as_ref().map(|d| d.status.clone()).unwrap_or(last);
                fresh.error = doc.and_then(|d| d.error);
            } else {
                fresh.status = "ok".into();
                fresh.error = None;
            }
            fresh.changed = 0;
            fresh.indexed_at = Some(now());
            sc = fresh;
            let _ = store.put_scope(&sc);
        }
    }

    /// Counts changed files without indexing them (when automatic indexing is off).
    fn scan_only(&self) {
        let store = self.store();
        let vaults = self.env().vaults;
        for mut sc in store.scopes() {
            if let Ok(p) = index::plan(&store, &sc, &vaults) {
                sc.changed = p.count();
                sc.scanned_at = Some(now());
                let _ = store.put_scope(&sc);
            }
        }
    }

    fn tick(self: &Arc<Self>) {
        self.snapshot();
        {
            let mut last = lock(&self.last_scan);
            if last.is_some_and(|t| t.elapsed() < SCAN_EVERY) {
                return;
            }
            *last = Some(Instant::now());
        }
        if self.store().scopes().is_empty() || lock(&self.job).running {
            return;
        }
        if self.cfg_bool("auto_index", true) {
            self.start_index(None, false);
        } else {
            self.scan_only();
        }
    }

    // ---------- questions ----------

    /// App knowledge passages (`knowledge.search`, `memory:read`). Any failure, a refused approval included, gives none.
    fn knowledge(&self, q: &str, first: usize) -> Vec<Cite> {
        let Ok(r) = self.host.app(
            "knowledge.search",
            json!({ "query": q, "q": q, "limit": 4 }),
        ) else {
            return vec![];
        };
        let list = r
            .as_array()
            .cloned()
            .or_else(|| r["items"].as_array().cloned())
            .or_else(|| r["results"].as_array().cloned())
            .unwrap_or_default();
        let pick = |v: &Value, keys: &[&str]| {
            keys.iter()
                .find_map(|k| {
                    v[*k]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(String::from)
                })
                .unwrap_or_default()
        };
        list.iter()
            .take(4)
            .enumerate()
            .filter_map(|(i, v)| {
                let text = pick(v, &["text", "snippet", "content", "summary", "body"]);
                (!text.is_empty()).then(|| Cite {
                    n: first + i,
                    kind: "memory".into(),
                    rel: pick(v, &["title", "name", "label"]),
                    path: pick(v, &["id", "ref", "path"]),
                    loc: String::new(),
                    text: clip(&text, 1400),
                })
            })
            .collect()
    }

    /// Passages for a question: document paragraphs first, then app knowledge when it is on.
    pub fn gather(
        &self,
        q: &str,
        scopes: &[String],
        limit: usize,
        knowledge: bool,
    ) -> (Vec<Cite>, Vec<String>, usize) {
        let (hits, terms) = search::search(&self.store(), q, scopes, limit);
        let mut cites: Vec<Cite> = hits
            .iter()
            .enumerate()
            .map(|(i, h)| answer::cite_of(i + 1, h))
            .collect();
        let searched = cites.len();
        if knowledge {
            let more = self.knowledge(q, cites.len() + 1);
            cites.extend(more);
        }
        (cites, terms, searched)
    }

    fn ask(&self, a: &Value) -> Rpc {
        let question = clip(&s(a, "question"), 500);
        if question.is_empty() {
            return Err(user("error.no_question"));
        }
        let scopes = self.enabled_scopes(&a["scopes"]);
        let (cites, terms, searched) = self.gather(&question, &scopes, TOP, self.use_knowledge());
        let id = new_id();
        let mut result = json!({ "id": id, "question": question, "found": false, "paragraphs": [], "citations": [], "searched": searched,
                                 "terms": terms, "at": now() });
        if !cites.is_empty() {
            let input = json!({ "question": question, "passages": answer::passages(&cites) });
            let value = self
                .host
                .model_json(
                    &self.model(),
                    &answer::ask_system(&self.lang()),
                    &input,
                    &answer::ask_schema(),
                    90,
                )
                .map_err(|_| user("error.model"))?;
            if value["found"].as_bool().unwrap_or(true) {
                let (paras, used) = answer::renumber(&answer::parse_paragraphs(&value), &cites);
                if !paras.is_empty() {
                    result["found"] = json!(true);
                    result["paragraphs"] = json!(paras);
                    result["citations"] = json!(used);
                }
            }
        }
        self.store()
            .put_question(&id, &question, &result)
            .map_err(|e| (-32603, e))?;
        Ok(result)
    }

    fn search(&self, a: &Value) -> Rpc {
        let query = clip(&s(a, "query"), 500);
        if query.is_empty() {
            return Err(user("error.no_question"));
        }
        let limit = a["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize;
        let scopes = self.enabled_scopes(&a["scopes"]);
        let (hits, terms) = search::search(&self.store(), &query, &scopes, limit);
        Ok(
            json!({ "results": hits.iter().enumerate().map(|(i, h)| json!({
            "rank": i + 1, "id": h.id, "text": h.text, "source": h.rel, "path": h.path, "loc": h.loc, "score": (h.score * 1000.0).round() / 1000.0, "scope": h.scope
        })).collect::<Vec<_>>(), "terms": terms }),
        )
    }
}
