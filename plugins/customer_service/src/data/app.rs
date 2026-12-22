use crate::data::ai;
use crate::data::engine::Engine;
use crate::data::model::*;
use crate::data::query::{self, AggSpec};
use crate::data::sources;
use crate::data::store::{Docs, Store};
use crate::data::suggest;
use crate::data::util::{ident, valid_id};
use crate::link::Link;
use crate::rpc::{NOT_FOUND, Rpc, lock, opt, s, user};
use crate::util::{clip, new_id, now};
use chrono::{Local, NaiveTime};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const METHODS: [&str; 35] = [
    "overview",
    "peek",
    "sources",
    "add_source",
    "update_source",
    "remove_source",
    "refresh_source",
    "xlsx_sheets",
    "save_manual",
    "preview",
    "objects",
    "draft_object",
    "save_object",
    "delete_object",
    "records",
    "distinct",
    "metrics",
    "metric",
    "save_metric",
    "delete_metric",
    "suggest_metrics",
    "query",
    "ai_properties",
    "ai_property",
    "save_ai_property",
    "delete_ai_property",
    "run_ai_property",
    "test_ai_property",
    "ai_results",
    "feedback",
    "approvals",
    "approve",
    "reject",
    "format_value",
    "jobs",
];

#[derive(Clone, Default)]
struct Env {
    dir: PathBuf,
    data: PathBuf,
    db: PathBuf,
    lang: String,
    config: Value,
}

#[derive(Clone, Serialize)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub done: usize,
    pub total: usize,
    pub started_at: String,
}

pub struct App {
    pub host: Link,
    env: RwLock<Env>,
    jobs: Mutex<HashMap<String, Job>>,
    secret: Mutex<Option<(Instant, Option<String>)>>,
    write: Mutex<()>,
}

fn source_view(s: &Source) -> Value {
    json!({
        "id": s.id, "name": s.name, "kind": s.kind, "url": s.url,
        "file": s.path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().to_string()),
        "file_size": s.file_size, "sheets": s.sheets, "schedule": s.schedule, "time": s.time, "header": s.header, "schema": s.schema,
        "status": s.status, "progress": s.progress, "error": s.error, "synced_at": s.synced_at, "added_at": s.added_at,
        "rows": s.rows(),
        "tables": s.tables.iter().map(|t| json!({ "name": t.name, "columns": t.columns, "rows": t.rows })).collect::<Vec<_>>(),
    })
}

fn same_definition(a: &AiProperty, b: &AiProperty) -> bool {
    a.kind == b.kind
        && a.inputs == b.inputs
        && a.prompt.trim() == b.prompt.trim()
        && a.categories == b.categories
        && a.target_lang == b.target_lang
}

impl App {
    pub fn new(host: Link) -> Self {
        App {
            host,
            env: RwLock::new(Env::default()),
            jobs: Mutex::new(HashMap::new()),
            secret: Mutex::new(None),
            write: Mutex::new(()),
        }
    }

    fn env(&self) -> Env {
        self.env.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn store(&self) -> Store {
        let env = self.env();
        Store::new(&env.data, &env.db)
    }

    fn model(&self) -> String {
        self.env().config["model"]
            .as_str()
            .unwrap_or("auto")
            .to_string()
    }

    fn lang(&self) -> String {
        self.env().lang
    }

    fn pg_url(&self) -> Option<String> {
        if let Some((at, v)) = lock(&self.secret).as_ref()
            && at.elapsed() < Duration::from_secs(30)
        {
            return v.clone();
        }
        let v = self.host.secret("postgres_url");
        *lock(&self.secret) = Some((Instant::now(), v.clone()));
        v
    }

    fn engine(&self) -> Engine {
        Engine::new(self.store(), self.pg_url())
    }

    /// Engine without the secret: enough for SQLite sources, and asks for the secret only when a Postgres object is read.
    fn engine_for_object(&self, object: &Object) -> Engine {
        let pg = self
            .store()
            .source(&object.source)
            .is_some_and(|s| s.kind == "postgres");
        Engine::new(self.store(), if pg { self.pg_url() } else { None })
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
                self.env.write().unwrap_or_else(|e| e.into_inner()).config = p["config"].clone();
                *lock(&self.secret) = None;
                Ok(Value::Null)
            }
            "lang_changed" => {
                self.env.write().unwrap_or_else(|e| e.into_inner()).lang =
                    p["lang"].as_str().unwrap_or("en").to_string();
                Ok(Value::Null)
            }
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    fn activate(&self, h: &Value) -> Rpc {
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
        }
        std::fs::create_dir_all(self.env().data).map_err(|e| (-32603, e.to_string()))?;
        self.store()
            .conn()
            .map_err(|e| (-32603, format!("storage: {e}")))?;
        // A sync that was running when the app quit is shown as failed, not as running forever.
        let store = self.store();
        for mut src in store
            .sources()
            .into_iter()
            .filter(|s| s.status == "syncing")
        {
            src.status = "error".into();
            src.progress = None;
            src.error = Some("error.interrupted".into());
            let _ = store.put(Docs::Sources, &src.id.clone(), &src);
        }
        Ok(Value::Null)
    }

    pub fn call(self: &Arc<Self>, method: &str, a: &Value) -> Rpc {
        let id = s(a, "id");
        let internal = |e: String| {
            if e.starts_with("error.") {
                user(e)
            } else {
                (-32603, e)
            }
        };
        match method {
            "overview" => Ok(self.overview()),
            "jobs" => Ok(json!({ "jobs": self.jobs() })),
            "sources" => Ok(
                json!({ "sources": self.store().sources().iter().map(source_view).collect::<Vec<_>>() }),
            ),
            "add_source" => self.add_source(a),
            "update_source" => self.update_source(&id, a),
            "remove_source" => self.remove_source(&id),
            "refresh_source" => {
                let ids: Vec<String> = if id.is_empty() {
                    self.store().sources().into_iter().map(|s| s.id).collect()
                } else {
                    vec![id]
                };
                let started: Vec<String> = ids.into_iter().filter(|i| self.start_sync(i)).collect();
                Ok(json!({ "started": started }))
            }
            "peek" => self.peek(a),
            "xlsx_sheets" => {
                let path = sources::inside(&self.store().root, &s(a, "path")).map_err(user)?;
                Ok(json!({ "sheets": crate::data::ingest::sheet_names(&path).map_err(user)? }))
            }
            "save_manual" => self.save_manual(a),
            "preview" => self.preview(a),
            "objects" => Ok(self.objects_json()),
            "draft_object" => self.draft_object(&s(a, "source"), &s(a, "table")),
            "save_object" => self.save_object(if a["object"].is_object() {
                &a["object"]
            } else {
                a
            }),
            "delete_object" => self.delete_object(&id),
            "records" => {
                let object = self.find_object(&s(a, "object"))?;
                self.engine_for_object(&object)
                    .records(&object, a)
                    .map_err(internal)
            }
            "distinct" => {
                let object = self.find_object(&s(a, "object"))?;
                self.engine_for_object(&object)
                    .distinct(&object, &s(a, "field"), a["limit"].as_i64().unwrap_or(50))
                    .map_err(internal)
            }
            "metrics" => Ok(self.metrics_json(opt(a, "object").as_deref())),
            "metric" => {
                let m = self.find_metric(&id)?;
                Ok(self.metric_view(&m))
            }
            "save_metric" => self.save_metric(
                if a["metric"].is_object() {
                    &a["metric"]
                } else {
                    a
                },
                a["propose"].as_bool().unwrap_or(false),
                opt(a, "requested_by"),
            ),
            "delete_metric" => {
                let used: Vec<String> = self
                    .store()
                    .metrics()
                    .into_iter()
                    .filter(|m| m.derived.as_ref().is_some_and(|d| d.a == id || d.b == id))
                    .map(|m| m.name)
                    .collect();
                if !used.is_empty() {
                    return Err(user("error.metric_in_use"));
                }
                self.store()
                    .delete(Docs::Metrics, &id)
                    .map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            "suggest_metrics" => self.suggest_metrics(a),
            "query" => self.query(a),
            "ai_properties" => Ok(self.ai_properties_json(opt(a, "object").as_deref())),
            "ai_property" => {
                let p = self
                    .store()
                    .ai_property(&id)
                    .ok_or(user("error.not_found"))?;
                Ok(self.ai_view(&p, true))
            }
            "save_ai_property" => self.save_ai_property(
                if a["property"].is_object() {
                    &a["property"]
                } else {
                    a
                },
                a["apply"].as_bool().unwrap_or(false),
            ),
            "delete_ai_property" => {
                let store = self.store();
                store
                    .delete(Docs::AiProperties, &id)
                    .map_err(|e| (-32603, e))?;
                let _ = store.ai_delete(&id, None);
                Ok(Value::Null)
            }
            "run_ai_property" => {
                let p = self
                    .store()
                    .ai_property(&id)
                    .ok_or(user("error.not_found"))?;
                Ok(
                    json!({ "started": self.start_ai_run(&p.id, a["all"].as_bool().unwrap_or(false)) }),
                )
            }
            "test_ai_property" => self.start_ai_test(&id, a),
            "ai_results" => self.ai_results(&id, a),
            "feedback" => self.feedback(a),
            "approvals" => {
                let store = self.store();
                let status = opt(a, "status");
                let (p, ap, r) = store.approval_counts();
                Ok(
                    json!({ "approvals": store.approvals(status.as_deref()), "counts": { "pending": p, "approved": ap, "rejected": r } }),
                )
            }
            "approve" => self.decide(&id, true, a),
            "reject" => self.decide(&id, false, a),
            "format_value" => {
                let lang = opt(a, "lang").unwrap_or_else(|| self.lang());
                Ok(
                    json!({ "text": crate::util::format_value(a["value"].as_f64().unwrap_or(0.0), &s(a, "unit"), &lang) }),
                )
            }
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    // ---------- overview ----------

    fn jobs(&self) -> Vec<Job> {
        let mut v: Vec<Job> = lock(&self.jobs).values().cloned().collect();
        v.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        v
    }

    fn overview(&self) -> Value {
        let store = self.store();
        let (pending, approved, rejected) = store.approval_counts();
        let has_pg = store.sources().iter().any(|s| s.kind == "postgres");
        json!({
            "sources": store.sources().iter().map(source_view).collect::<Vec<_>>(),
            "objects": self.objects_json()["objects"],
            "ai_properties": self.ai_properties_json(None)["ai_properties"],
            "metrics": self.metrics_json(None)["metrics"],
            "approvals": { "pending": pending, "approved": approved, "rejected": rejected },
            "jobs": self.jobs(),
            "lang": self.lang(),
            "postgres_url_set": if has_pg { json!(self.pg_url().is_some()) } else { Value::Null },
        })
    }

    // ---------- sources ----------

    fn add_source(self: &Arc<Self>, a: &Value) -> Rpc {
        let kind = s(a, "kind");
        if !SOURCE_KINDS.contains(&kind.as_str()) {
            return Err(user("error.bad_kind"));
        }
        let store = self.store();
        let id = new_id();
        let mut src = Source {
            id: id.clone(),
            name: clip(&s(a, "name"), 120),
            kind: kind.clone(),
            header: a["header"].as_bool().unwrap_or(true),
            status: "syncing".into(),
            added_at: now(),
            schedule: "manual".into(),
            time: opt(a, "time")
                .filter(|t| NaiveTime::parse_from_str(t, "%H:%M").is_ok())
                .unwrap_or_else(|| "06:00".into()),
            ..Default::default()
        };
        match kind.as_str() {
            "csv_file" | "xlsx" => {
                let path = if let (true, Some(text)) = (kind == "csv_file", a["text"].as_str()) {
                    sources::keep_text(&store, &id, text).map_err(|e| (-32603, e))?
                } else {
                    sources::inside(&store.root, &s(a, "path"))
                        .map_err(user)?
                        .to_string_lossy()
                        .to_string()
                };
                if src.name.is_empty() {
                    src.name = opt(a, "file_name").unwrap_or_else(|| {
                        std::path::Path::new(&path)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    });
                }
                src.path = Some(path);
                src.sheets = a["sheets"]
                    .as_array()
                    .map(|v| {
                        v.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
            }
            "csv_url" => {
                let url = s(a, "url");
                if !crate::data::ingest::valid_url(&url) {
                    return Err(user("error.invalid_url"));
                }
                if src.name.is_empty() {
                    src.name = url::Url::parse(&url)
                        .ok()
                        .and_then(|u| u.host_str().map(String::from))
                        .unwrap_or_default();
                }
                src.url = Some(url);
                src.schedule = if s(a, "schedule") == "manual" {
                    "manual".into()
                } else {
                    "daily".into()
                };
            }
            "manual" => {
                if src.name.is_empty() {
                    return Err(user("error.need_name"));
                }
                let columns: Vec<Column> =
                    serde_json::from_value(a["columns"].clone()).unwrap_or_default();
                let rows: Vec<Vec<String>> =
                    serde_json::from_value(a["rows"].clone()).unwrap_or_default();
                let columns = if columns.is_empty() {
                    vec![Column {
                        name: "column 1".into(),
                        kind: "text".into(),
                    }]
                } else {
                    columns
                };
                sources::save_manual(&store, &mut src, columns, rows).map_err(user)?;
                src.schedule = "none".into();
                src.status = "ok".into();
                src.synced_at = Some(now());
                store
                    .put(Docs::Sources, &id, &src)
                    .map_err(|e| (-32603, e))?;
                return Ok(source_view(&src));
            }
            "postgres" => {
                if store.sources().iter().any(|s| s.kind == "postgres") {
                    return Err(user("error.one_postgres"));
                }
                *lock(&self.secret) = None;
                let url = self.pg_url().ok_or(user("error.no_pg_url"))?;
                if src.name.is_empty() {
                    src.name = url
                        .parse::<postgres::Config>()
                        .ok()
                        .and_then(|c| c.get_dbname().map(String::from))
                        .unwrap_or_else(|| "postgres".into());
                }
                src.schema = opt(a, "schema");
                src.schedule = "query".into();
            }
            _ => {}
        }
        if src.name.is_empty() {
            src.name = kind.clone();
        }
        // The first read happens now, so a wrong address or file is reported to the person who added it.
        let pg = if kind == "postgres" {
            self.pg_url()
        } else {
            None
        };
        let _guard = lock(&self.write);
        match sources::sync(&store, &mut src, pg.as_deref()) {
            Ok(()) => {
                src.status = "ok".into();
                src.synced_at = Some(now());
                src.error = None;
                store
                    .put(Docs::Sources, &id, &src)
                    .map_err(|e| (-32603, e))?;
                Ok(source_view(&src))
            }
            Err(e) => {
                sources::forget(&store, &src);
                Err(user(e))
            }
        }
    }

    fn update_source(self: &Arc<Self>, id: &str, a: &Value) -> Rpc {
        let store = self.store();
        let mut src = store.source(id).ok_or(user("error.not_found"))?;
        if let Some(n) = opt(a, "name") {
            src.name = clip(&n, 120);
        }
        if let Some(u) = opt(a, "url").filter(|_| src.kind == "csv_url") {
            if !crate::data::ingest::valid_url(&u) {
                return Err(user("error.invalid_url"));
            }
            src.url = Some(u);
        }
        if let Some(sc) = opt(a, "schedule").filter(|x| ["manual", "daily"].contains(&x.as_str())) {
            src.schedule = sc;
        }
        if let Some(t) = opt(a, "time").filter(|t| NaiveTime::parse_from_str(t, "%H:%M").is_ok()) {
            src.time = t;
        }
        if let Some(h) = a["header"].as_bool() {
            src.header = h;
        }
        if let Some(sh) = a["sheets"].as_array() {
            src.sheets = sh
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
        }
        if src.kind == "postgres" && a.get("schema").is_some() {
            src.schema = opt(a, "schema");
        }
        store
            .put(Docs::Sources, id, &src)
            .map_err(|e| (-32603, e))?;
        Ok(source_view(&src))
    }

    fn remove_source(&self, id: &str) -> Rpc {
        let store = self.store();
        let src = store.source(id).ok_or(user("error.not_found"))?;
        if src.kind == "cx" {
            return Err(user("error.cx_source"));
        }
        let _guard = lock(&self.write);
        let objects: Vec<Object> = store
            .objects()
            .into_iter()
            .filter(|o| o.source == id)
            .collect();
        let mut removed = (0, 0, 0);
        for o in &objects {
            let r = self.remove_object_parts(&store, &o.id);
            removed.1 += r.0;
            removed.2 += r.1;
            let _ = store.delete(Docs::Objects, &o.id);
            removed.0 += 1;
        }
        sources::forget(&store, &src);
        store.delete(Docs::Sources, id).map_err(|e| (-32603, e))?;
        Ok(
            json!({ "removed": { "objects": removed.0, "metrics": removed.1, "ai_properties": removed.2 } }),
        )
    }

    /// Removes the metrics and AI properties of an object. Returns how many of each.
    fn remove_object_parts(&self, store: &Store, object: &str) -> (usize, usize) {
        let metrics: Vec<Metric> = store
            .metrics()
            .into_iter()
            .filter(|m| m.object == object)
            .collect();
        let props: Vec<AiProperty> = store
            .ai_properties()
            .into_iter()
            .filter(|p| p.object == object)
            .collect();
        let gone: Vec<&str> = metrics.iter().map(|m| m.id.as_str()).collect();
        let mut n = 0;
        for m in store.metrics() {
            if gone.contains(&m.id.as_str())
                || m.derived
                    .as_ref()
                    .is_some_and(|d| gone.contains(&d.a.as_str()) || gone.contains(&d.b.as_str()))
            {
                let _ = store.delete(Docs::Metrics, &m.id);
                n += 1;
            }
        }
        for p in &props {
            let _ = store.delete(Docs::AiProperties, &p.id);
            let _ = store.ai_delete(&p.id, None);
        }
        (n, props.len())
    }

    fn save_manual(&self, a: &Value) -> Rpc {
        let id = s(a, "id");
        if id.is_empty() {
            return Err(user("error.not_found"));
        }
        let store = self.store();
        let mut src = store.source(&id).ok_or(user("error.not_found"))?;
        if src.kind != "manual" {
            return Err(user("error.bad_kind"));
        }
        if let Some(n) = opt(a, "name") {
            src.name = clip(&n, 120);
        }
        let columns: Vec<Column> =
            serde_json::from_value(a["columns"].clone()).map_err(|_| user("error.need_columns"))?;
        let rows: Vec<Vec<String>> = serde_json::from_value(a["rows"].clone()).unwrap_or_default();
        let _guard = lock(&self.write);
        sources::save_manual(&store, &mut src, columns, rows).map_err(user)?;
        src.synced_at = Some(now());
        src.status = "ok".into();
        store
            .put(Docs::Sources, &id, &src)
            .map_err(|e| (-32603, e))?;
        Ok(source_view(&src))
    }

    fn start_job(
        self: &Arc<Self>,
        key: String,
        kind: &str,
        target: &str,
        total: usize,
        work: impl FnOnce(&Arc<App>) + Send + 'static,
    ) -> bool {
        {
            let mut jobs = lock(&self.jobs);
            if jobs.contains_key(&key) {
                return false;
            }
            jobs.insert(
                key.clone(),
                Job {
                    id: key.clone(),
                    kind: kind.into(),
                    target: target.into(),
                    done: 0,
                    total,
                    started_at: now(),
                },
            );
        }
        let app = self.clone();
        thread::spawn(move || {
            if catch_unwind(AssertUnwindSafe(|| work(&app))).is_err() {
                eprintln!("job {key} panicked");
            }
            lock(&app.jobs).remove(&key);
        });
        true
    }

    fn set_job(&self, key: &str, done: usize, total: usize) {
        if let Some(j) = lock(&self.jobs).get_mut(key) {
            j.done = done;
            j.total = total;
        }
    }

    fn start_sync(self: &Arc<Self>, id: &str) -> bool {
        let store = self.store();
        let Some(mut src) = store.source(id) else {
            return false;
        };
        if src.kind == "manual" {
            return false;
        }
        let key = format!("sync:{id}");
        if lock(&self.jobs).contains_key(&key) {
            return false;
        }
        src.status = "syncing".into();
        src.progress = Some(0);
        let _ = store.put(Docs::Sources, id, &src);
        let target = id.to_string();
        self.start_job(key, "sync", id, 1, move |app| app.run_sync(&target))
    }

    fn run_sync(self: &Arc<Self>, id: &str) {
        let store = self.store();
        let Some(mut src) = store.source(id) else {
            return;
        };
        let pg = if src.kind == "postgres" {
            self.pg_url()
        } else {
            None
        };
        let result = {
            let _guard = lock(&self.write);
            sources::sync(&store, &mut src, pg.as_deref())
        };
        // The document may have been renamed meanwhile: keep the person's fields, take the new tables.
        let mut latest = store.source(id).unwrap_or(src.clone());
        latest.progress = None;
        match result {
            Ok(()) => {
                latest.tables = src.tables;
                latest.file_size = src.file_size;
                if src.kind == "postgres" {
                    latest.url = src.url;
                }
                latest.status = "ok".into();
                latest.error = None;
                latest.synced_at = Some(now());
            }
            Err(e) => {
                eprintln!("sync {id}: {e}");
                latest.status = "error".into();
                latest.error = Some(e);
                self.host.notice(
                    "notice.sync_failed",
                    json!({ "name": latest.name }),
                    "error",
                );
            }
        }
        let ok = latest.status == "ok";
        let _ = store.put(Docs::Sources, id, &latest);
        if ok {
            let objects: Vec<String> = store
                .objects()
                .into_iter()
                .filter(|o| o.source == id)
                .map(|o| o.id)
                .collect();
            for p in store
                .ai_properties()
                .into_iter()
                .filter(|p| p.run == "new" && objects.contains(&p.object))
            {
                self.start_ai_run(&p.id, false);
            }
        }
    }

    /// Reads a CSV address once without saving it, for the add form.
    fn peek(&self, a: &Value) -> Rpc {
        let url = s(a, "url");
        if !crate::data::ingest::valid_url(&url) {
            return Err(user("error.bad_url"));
        }
        let text =
            crate::data::ingest::fetch(&crate::data::ingest::csv_address(&url)).map_err(user)?;
        let raw = crate::data::ingest::parse_csv(&text, a["header"].as_bool().unwrap_or(true))
            .map_err(user)?;
        let columns = crate::data::ingest::infer_kinds(&raw);
        let rows: Vec<Vec<Value>> = raw
            .rows
            .iter()
            .take(20)
            .map(|r| {
                columns
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let v = r.get(i).map(String::as_str).unwrap_or("");
                        if v.is_empty() {
                            Value::Null
                        } else if c.kind == "number" {
                            crate::data::util::parse_number(v)
                                .map(|n| json!(n))
                                .unwrap_or(json!(v))
                        } else {
                            json!(v)
                        }
                    })
                    .collect()
            })
            .collect();
        Ok(json!({ "columns": columns, "rows": rows, "total": raw.rows.len() }))
    }

    fn preview(&self, a: &Value) -> Rpc {
        let limit = a["limit"].as_i64().unwrap_or(20);
        let store = self.store();
        let (src, table) = if let Some(o) = opt(a, "object") {
            let o = self.find_object(&o)?;
            (
                store.source(&o.source).ok_or(user("error.no_source"))?,
                o.table,
            )
        } else {
            let src = store
                .source(&s(a, "source"))
                .ok_or(user("error.not_found"))?;
            let table = opt(a, "table")
                .or_else(|| src.tables.first().map(|t| t.name.clone()))
                .ok_or(user("error.no_table"))?;
            (src, table)
        };
        let engine = Engine::new(
            store,
            if src.kind == "postgres" {
                self.pg_url()
            } else {
                None
            },
        );
        engine.preview(&src, &table, limit).map_err(user)
    }

    // ---------- ontology ----------

    fn find_object(&self, id_or_name: &str) -> Result<Object, (i64, String)> {
        let store = self.store();
        store
            .object(id_or_name)
            .or_else(|| store.objects().into_iter().find(|o| o.name == id_or_name))
            .ok_or(user("error.no_object"))
    }

    fn objects_json(&self) -> Value {
        let store = self.store();
        let sources = store.sources();
        let metrics = store.metrics();
        let props = store.ai_properties();
        let objects: Vec<Value> = store
            .objects()
            .iter()
            .map(|o| {
                let src = sources.iter().find(|s| s.id == o.source);
                let rows = src.and_then(|s| s.table(&o.table)).map(|t| t.rows);
                let mut v = serde_json::to_value(o).unwrap_or_default();
                v["source_name"] = json!(src.map(|s| s.name.clone()));
                v["source_kind"] = json!(src.map(|s| s.kind.clone()));
                v["rows"] = json!(rows);
                v["metrics"] = json!(metrics.iter().filter(|m| m.object == o.id).map(|m| json!({ "id": m.id, "name": m.name })).collect::<Vec<_>>());
                v["ai_properties"] = json!(props.iter().filter(|p| p.object == o.id).map(|p| json!({ "id": p.id, "name": p.name, "kind": p.kind, "inputs": p.inputs, "group": p.group })).collect::<Vec<_>>());
                v
            })
            .collect();
        json!({ "objects": objects })
    }

    fn draft_object(&self, source: &str, table: &str) -> Rpc {
        let store = self.store();
        let src = store.source(source).ok_or(user("error.no_source"))?;
        let info = src
            .table(table)
            .or(src.tables.first())
            .ok_or(user("error.no_table"))?
            .clone();
        let idlike = |n: &str| {
            let l = n.to_lowercase();
            l == "id"
                || l.ends_with("_id")
                || l.ends_with("id")
                || l.contains("번호")
                || l.contains("key")
                || l.contains("코드")
        };
        let key = info
            .columns
            .iter()
            .find(|c| idlike(&c.name))
            .or(info.columns.first())
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let time = info
            .columns
            .iter()
            .find(|c| c.kind == "date")
            .map(|c| c.name.clone());
        let categories = self.category_columns(&src, &info, &key);
        let mut properties = Vec::new();
        for c in &info.columns {
            let kind = if categories.contains(&c.name) {
                "category".into()
            } else {
                c.kind.clone()
            };
            properties.push(Property {
                column: c.name.clone(),
                name: c.name.clone(),
                kind,
                group: String::new(),
            });
        }
        let o = Object {
            id: String::new(),
            name: info.name.clone(),
            source: src.id.clone(),
            table: info.name.clone(),
            key,
            time,
            properties,
            ..Default::default()
        };
        Ok(serde_json::to_value(o).unwrap_or_default())
    }

    /// Text columns with few different values. Postgres tables are judged by their first 5,000 rows.
    fn category_columns(&self, src: &Source, info: &TableInfo, key: &str) -> Vec<String> {
        let texts: Vec<&str> = info
            .columns
            .iter()
            .filter(|c| c.kind == "text" && c.name != key)
            .map(|c| c.name.as_str())
            .collect();
        if texts.is_empty() {
            return vec![];
        }
        let pg = src.kind == "postgres";
        let from = if pg {
            format!("(SELECT * FROM {} LIMIT 5000) s", info.sql)
        } else {
            ident(&info.sql)
        };
        let counts: Vec<String> = texts
            .iter()
            .map(|c| format!("count(DISTINCT CAST({} AS TEXT))", ident(c)))
            .collect();
        let sql = format!("SELECT count(*), {} FROM {from}", counts.join(", "));
        let n = texts.len() + 1;
        let row: Vec<f64> = if pg {
            let url = self.pg_url().unwrap_or_default();
            match crate::data::pg::query(&url, &sql, &[], &(0..n).collect::<Vec<_>>()) {
                Ok(rows) => rows
                    .into_iter()
                    .flatten()
                    .filter_map(|c| match c {
                        crate::data::pg::Cell::Num(v) => v,
                        _ => None,
                    })
                    .collect(),
                Err(_) => vec![],
            }
        } else {
            self.store()
                .conn()
                .and_then(|conn| {
                    conn.query_row(&sql, [], |r| {
                        (0..n)
                            .map(|i| r.get::<_, i64>(i).map(|v| v as f64))
                            .collect()
                    })
                    .map_err(|e| e.to_string())
                })
                .unwrap_or_default()
        };
        let Some((&rows, counts)) = row.split_first() else {
            return vec![];
        };
        texts
            .iter()
            .zip(counts)
            .filter(|&(_, &d)| rows >= 10.0 && d <= 30.0 && d <= rows * 0.5)
            .map(|(c, _)| c.to_string())
            .collect()
    }

    fn save_object(&self, a: &Value) -> Rpc {
        let mut o: Object =
            serde_json::from_value(a.clone()).map_err(|_| user("error.bad_object"))?;
        let store = self.store();
        let src = store.source(&o.source).ok_or(user("error.no_source"))?;
        let info = src.table(&o.table).ok_or(user("error.no_table"))?;
        let has = |c: &str| info.columns.iter().any(|x| x.name == c);
        o.name = clip(&o.name, 80);
        if o.name.is_empty() {
            return Err(user("error.need_name"));
        }
        if !has(&o.key) {
            return Err(user("error.need_key"));
        }
        if let Some(t) = &o.time {
            if t.is_empty() {
                o.time = None;
            } else if !info
                .columns
                .iter()
                .any(|x| &x.name == t && x.kind == "date")
            {
                return Err(user("error.need_date"));
            }
        }
        if let Some(sc) = &o.status_column {
            if sc.is_empty() {
                o.status_column = None;
            } else if !has(sc) {
                return Err(user("error.unknown_field"));
            }
        }
        if o.properties.is_empty() {
            o.properties = info
                .columns
                .iter()
                .map(|c| Property {
                    column: c.name.clone(),
                    name: c.name.clone(),
                    kind: c.kind.clone(),
                    group: String::new(),
                })
                .collect();
        }
        for p in o.properties.iter_mut() {
            if !has(&p.column) {
                return Err(user("error.unknown_field"));
            }
            if !PROPERTY_KINDS.contains(&p.kind.as_str()) {
                p.kind = "text".into();
            }
            if p.name.trim().is_empty() {
                p.name = p.column.clone();
            }
            p.name = clip(&p.name, 80);
            p.group = clip(&p.group, 40);
        }
        o.states = o
            .states
            .iter()
            .map(|x| clip(x, 40))
            .filter(|x| !x.is_empty())
            .take(12)
            .collect();
        if o.id.is_empty() || !valid_id(&o.id) {
            o.id = new_id();
        }
        for r in &o.relations {
            if !has(&r.column) || (r.to != o.id && store.object(&r.to).is_none()) {
                return Err(user("error.bad_relation"));
            }
        }
        o.updated_at = now();
        store
            .put(Docs::Objects, &o.id.clone(), &o)
            .map_err(|e| (-32603, e))?;
        Ok(serde_json::to_value(&o).unwrap_or_default())
    }

    fn delete_object(&self, id: &str) -> Rpc {
        let store = self.store();
        store.object(id).ok_or(user("error.no_object"))?;
        let (m, p) = self.remove_object_parts(&store, id);
        for mut o in store.objects() {
            let before = o.relations.len();
            o.relations.retain(|r| r.to != id);
            if o.relations.len() != before {
                let _ = store.put(Docs::Objects, &o.id.clone(), &o);
            }
        }
        store.delete(Docs::Objects, id).map_err(|e| (-32603, e))?;
        Ok(json!({ "removed": { "metrics": m, "ai_properties": p } }))
    }

    // ---------- metrics ----------

    fn find_metric(&self, id_or_name: &str) -> Result<Metric, (i64, String)> {
        let store = self.store();
        store
            .metric(id_or_name)
            .or_else(|| store.metrics().into_iter().find(|m| m.name == id_or_name))
            .ok_or(user("error.no_metric"))
    }

    fn metric_view(&self, m: &Metric) -> Value {
        let store = self.store();
        let mut v = serde_json::to_value(m).unwrap_or_default();
        v["kind"] = json!(m.kind_label());
        v["object_name"] = json!(store.object(&m.object).map(|o| o.name));
        if let Some(d) = &m.derived {
            v["a_name"] = json!(store.metric(&d.a).map(|x| x.name));
            v["b_name"] = json!(store.metric(&d.b).map(|x| x.name));
        }
        v
    }

    fn metrics_json(&self, object: Option<&str>) -> Value {
        let list: Vec<Value> = self
            .store()
            .metrics()
            .iter()
            .filter(|m| object.is_none_or(|o| m.object == o))
            .map(|m| self.metric_view(m))
            .collect();
        json!({ "metrics": list })
    }

    /// Checks a metric definition against its object and turns names of derived parts into ids.
    fn clean_metric(&self, a: &Value) -> Result<Metric, (i64, String)> {
        let mut m: Metric =
            serde_json::from_value(a.clone()).map_err(|_| user("error.bad_metric"))?;
        let store = self.store();
        m.name = clip(&m.name, 80);
        if m.name.is_empty() {
            return Err(user("error.need_name"));
        }
        m.description = clip(&m.description, 300);
        m.unit = clip(&m.unit, 16);
        if !["up", "down"].contains(&m.good_direction.as_str()) {
            m.good_direction = "up".into();
        }
        if !GRAINS.contains(&m.grain.as_str()) {
            m.grain = "day".into();
        }
        if m.id.is_empty() || !valid_id(&m.id) {
            m.id = new_id();
        }
        if m.calc == "derived" {
            let d = m.derived.as_mut().ok_or(user("error.bad_derived"))?;
            if !DERIVED_OPS.contains(&d.op.as_str()) {
                return Err(user("error.bad_derived"));
            }
            for part in [&mut d.a, &mut d.b] {
                let found = store
                    .metric(part)
                    .or_else(|| store.metrics().into_iter().find(|x| &x.name == part))
                    .ok_or(user("error.no_metric"))?;
                *part = found.id;
            }
            if d.a == m.id || d.b == m.id {
                return Err(user("error.metric_loop"));
            }
            if !(d.scale.is_finite() && d.scale != 0.0) {
                d.scale = 1.0;
            }
            m.object = store.metric(&d.a).map(|x| x.object).unwrap_or_default();
            m.agg = String::new();
            m.field = None;
            m.filters.clear();
            m.sla = None;
            return Ok(m);
        }
        m.calc = "aggregate".into();
        m.derived = None;
        let object = self.find_object(&m.object)?;
        m.object = object.id.clone();
        if !AGGS.contains(&m.agg.as_str()) {
            // `p90` style names are accepted too.
            if let Some(p) = m.agg.strip_prefix('p').and_then(|p| p.parse::<u32>().ok()) {
                m.agg = "percentile".into();
                m.percentile = Some(p);
            } else {
                return Err(user("error.bad_agg"));
            }
        }
        if m.agg != "percentile" {
            m.percentile = None;
        }
        if m.agg != "sla" {
            m.sla = None;
        }
        m.field = m.field.filter(|f| !f.is_empty());
        m.time = m.time.filter(|f| !f.is_empty());
        m.by.retain(|b| !b.is_empty());
        let engine = self.engine_for_object(&object);
        let (t, _) = engine.target(&object).map_err(user)?;
        for b in &m.by {
            if !(t.fields.contains_key(b)
                || b.strip_prefix("ai:")
                    .is_some_and(|id| t.ai.contains_key(id)))
            {
                return Err(user("error.unknown_field"));
            }
        }
        let time = m.time.clone().or(object.time.clone());
        let spec = AggSpec {
            agg: &m.agg,
            percentile: m.percentile,
            field: m.field.as_deref(),
            sla: m.sla.as_ref(),
            filters: &m.filters,
            time: time.as_deref(),
            from: None,
            to_excl: None,
            grain: Some("day"),
            by: None,
        };
        if time.is_none() {
            let mut s2 = spec;
            s2.grain = None;
            query::aggregate(&t, &s2).map_err(user)?;
        } else {
            query::aggregate(&t, &spec).map_err(user)?;
        }
        Ok(m)
    }

    fn save_metric(&self, a: &Value, propose: bool, by: Option<String>) -> Rpc {
        let mut m = self.clean_metric(a)?;
        m.updated_at = now();
        let store = self.store();
        if propose {
            let before = store.metric(&m.id);
            let ap = Approval {
                id: new_id(),
                kind: "metric_change".into(),
                target: m.id.clone(),
                target_name: m.name.clone(),
                object_name: store.object(&m.object).map(|o| o.name).unwrap_or_default(),
                requested_by: by.unwrap_or_else(|| "agent".into()),
                status: "pending".into(),
                at: now(),
                before: before
                    .map(|b| serde_json::to_value(b).unwrap_or_default())
                    .unwrap_or(Value::Null),
                after: serde_json::to_value(&m).unwrap_or_default(),
                ..Default::default()
            };
            store.save_approval(&ap).map_err(|e| (-32603, e))?;
            return Ok(json!({ "approval": ap }));
        }
        store
            .put(Docs::Metrics, &m.id.clone(), &m)
            .map_err(|e| (-32603, e))?;
        Ok(self.metric_view(&m))
    }

    fn query(&self, a: &Value) -> Rpc {
        let m = if a["definition"].is_object() {
            let mut d = a["definition"].clone();
            if d["name"].as_str().unwrap_or_default().is_empty() {
                d["name"] = json!("preview");
            }
            self.clean_metric(&d)?
        } else {
            let key = a["metric"]
                .as_str()
                .map(String::from)
                .or_else(|| opt(a, "id"))
                .unwrap_or_default();
            self.find_metric(&key)?
        };
        let engine = self.engine_for_metric(&m);
        let ask = engine.ask_from(&m, a).map_err(user)?;
        engine.query_json(&m, &ask).map_err(user)
    }

    fn engine_for_metric(&self, m: &Metric) -> Engine {
        let store = self.store();
        let mut pg = false;
        let mut stack = vec![m.clone()];
        let mut seen = 0;
        while let Some(x) = stack.pop() {
            seen += 1;
            if seen > 16 {
                break;
            }
            if let Some(d) = &x.derived {
                stack.extend(store.metric(&d.a));
                stack.extend(store.metric(&d.b));
            } else if let Some(o) = store.object(&x.object) {
                pg |= store
                    .source(&o.source)
                    .is_some_and(|s| s.kind == "postgres");
            }
        }
        Engine::new(store, if pg { self.pg_url() } else { None })
    }

    fn suggest_metrics(&self, a: &Value) -> Rpc {
        let store = self.store();
        let mut ids: Vec<String> = a["objects"]
            .as_array()
            .map(|v| {
                v.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(o) = opt(a, "object") {
            ids.push(o);
        }
        let objects: Vec<Object> = if ids.is_empty() {
            store.objects()
        } else {
            ids.iter()
                .filter_map(|i| self.find_object(i).ok())
                .collect()
        };
        if objects.is_empty() {
            return Err(user("error.no_object"));
        }
        let engine = self.engine();
        let existing = store.metrics();
        let input = suggest::input(&engine, &objects, &existing);
        let value = self
            .host
            .model_json(
                &self.model(),
                &suggest::system_prompt(&self.lang()),
                &input,
                &suggest::schema(),
                90,
            )
            .map_err(|e| {
                eprintln!("suggest: {e}");
                user("error.model")
            })?;
        let mut cands: Vec<Metric> = value["candidates"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|c| suggest::to_metric(&engine, c, &objects))
            .filter(|m| !existing.iter().any(|e| e.name == m.name))
            .take(8)
            .collect();
        let mut names = std::collections::HashSet::new();
        cands.retain(|m| names.insert(m.name.clone()));
        let by_name: HashMap<String, Metric> =
            cands.iter().map(|m| (m.name.clone(), m.clone())).collect();
        // A derived candidate is kept only when both parts are other candidates or saved metrics.
        cands.retain(|m| {
            m.derived.as_ref().is_none_or(|d| {
                [&d.a, &d.b].iter().all(|r| {
                    by_name.get(*r).is_some_and(|x| x.derived.is_none())
                        || existing.iter().any(|e| &e.name == *r || &e.id == *r)
                })
            })
        });
        let lang = self.lang();
        let out: Vec<Value> = cands
            .iter()
            .map(|m| {
                let preview = suggest::preview_total(&engine, m, &by_name, 0);
                let mut v = serde_json::to_value(m).unwrap_or_default();
                v["kind"] = json!(m.kind_label());
                v["object_name"] = json!(
                    objects
                        .iter()
                        .find(|o| o.id == m.object)
                        .map(|o| o.name.clone())
                );
                if let Some(d) = &m.derived {
                    let names: Vec<String> = [&d.a, &d.b]
                        .iter()
                        .filter_map(|r| {
                            by_name.get(*r).map(|x| x.object.clone()).or_else(|| {
                                existing
                                    .iter()
                                    .find(|e| &e.name == *r || &e.id == *r)
                                    .map(|e| e.object.clone())
                            })
                        })
                        .filter_map(|oid| {
                            objects.iter().find(|o| o.id == oid).map(|o| o.name.clone())
                        })
                        .collect();
                    v["object_name"] = json!(names.join(", "));
                }
                v["preview"] = json!(preview);
                v["preview_text"] =
                    json!(preview.map(|p| crate::util::format_value(p, &m.unit, &lang)));
                v
            })
            .collect();
        Ok(json!({ "candidates": out }))
    }

    // ---------- AI properties ----------

    fn ai_view(&self, p: &AiProperty, detail: bool) -> Value {
        let store = self.store();
        let (n, ok, fixed) = store.ai_counts(&p.id);
        let mut v = serde_json::to_value(p).unwrap_or_default();
        v["object_name"] = json!(store.object(&p.object).map(|o| o.name));
        v["values"] = json!(n);
        v["feedback"] = json!(ok + fixed);
        v["accuracy"] = json!(if ok + fixed > 0 {
            Some(ok as f64 / (ok + fixed) as f64 * 100.0)
        } else {
            None
        });
        let pending = store.pending_approval("criteria_change", &p.id);
        v["pending"] = json!(pending.as_ref().map(|a| a.id.clone()));
        v["running"] = json!(lock(&self.jobs).values().any(|j| j.target == p.id));
        if detail {
            let since = (chrono::Utc::now() - chrono::Duration::days(7))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            v["counts_7d"] = json!(
                store
                    .ai_value_counts(&p.id, Some(&since))
                    .into_iter()
                    .map(|(k, c)| json!({ "value": k, "count": c }))
                    .collect::<Vec<_>>()
            );
            v["draft"] = pending.map(|a| a.after).unwrap_or(Value::Null);
        }
        v
    }

    fn ai_properties_json(&self, object: Option<&str>) -> Value {
        let list: Vec<Value> = self
            .store()
            .ai_properties()
            .iter()
            .filter(|p| object.is_none_or(|o| p.object == o))
            .map(|p| self.ai_view(p, false))
            .collect();
        json!({ "ai_properties": list })
    }

    fn clean_ai(&self, a: &Value) -> Result<AiProperty, (i64, String)> {
        let mut p: AiProperty =
            serde_json::from_value(a.clone()).map_err(|_| user("error.bad_property"))?;
        p.name = clip(&p.name, 80);
        if p.name.is_empty() {
            return Err(user("error.need_name"));
        }
        if !AI_KINDS.contains(&p.kind.as_str()) {
            return Err(user("error.bad_kind"));
        }
        let object = self
            .store()
            .object(&p.object)
            .ok_or(user("error.no_object"))?;
        let src = self
            .store()
            .source(&object.source)
            .ok_or(user("error.no_source"))?;
        let table = src.table(&object.table).ok_or(user("error.no_table"))?;
        p.inputs.retain(|i| !i.is_empty());
        p.inputs.dedup();
        if p.inputs.is_empty()
            || p.inputs
                .iter()
                .any(|i| !table.columns.iter().any(|c| &c.name == i))
        {
            return Err(user("error.need_inputs"));
        }
        p.categories = p
            .categories
            .into_iter()
            .map(|c| Category {
                value: clip(&c.value, 60),
                rule: clip(&c.rule, 300),
            })
            .filter(|c| !c.value.is_empty())
            .take(40)
            .collect();
        if p.kind == "classify" && p.categories.len() < 2 {
            return Err(user("error.need_categories"));
        }
        if p.kind != "classify" {
            p.categories.clear();
        }
        if p.kind == "translate"
            && p.target_lang
                .as_deref()
                .is_none_or(|l| !crate::LANGS.contains(&l))
        {
            p.target_lang = Some(self.lang());
        }
        p.prompt = clip(&p.prompt, 4000);
        if !AI_RUNS.contains(&p.run.as_str()) {
            p.run = "manual".into();
        }
        if NaiveTime::parse_from_str(&p.time, "%H:%M").is_err() {
            p.time = "07:00".into();
        }
        if p.model.is_empty() {
            p.model = "auto".into();
        }
        p.group = clip(&p.group, 40);
        p.threshold = if p.threshold.is_finite() {
            p.threshold.clamp(0.0, 1.0)
        } else {
            0.6
        };
        if p.id.is_empty() || !valid_id(&p.id) {
            p.id = new_id();
        }
        Ok(p)
    }

    fn save_ai_property(self: &Arc<Self>, a: &Value, apply: bool) -> Rpc {
        let mut p = self.clean_ai(a)?;
        let store = self.store();
        let old = store.ai_property(&p.id);
        if let Some(old) = &old {
            p.last_run_at = old.last_run_at.clone();
            p.last_run_date = old.last_run_date.clone();
            p.last_test = old.last_test.clone();
            p.object = old.object.clone();
            let (values, _, _) = store.ai_counts(&p.id);
            // A new definition for a property that already has values waits for approval.
            if values > 0 && !same_definition(old, &p) && !apply {
                let mut draft = old.clone();
                draft.name = p.name.clone();
                draft.run = p.run.clone();
                draft.time = p.time.clone();
                draft.model = p.model.clone();
                draft.group = p.group.clone();
                draft.threshold = p.threshold;
                draft.updated_at = now();
                store
                    .put(Docs::AiProperties, &p.id.clone(), &draft)
                    .map_err(|e| (-32603, e))?;
                let mut ap = store
                    .pending_approval("criteria_change", &p.id)
                    .unwrap_or(Approval {
                        id: new_id(),
                        kind: "criteria_change".into(),
                        target: p.id.clone(),
                        requested_by: opt(a, "requested_by").unwrap_or_else(|| "me".into()),
                        status: "pending".into(),
                        ..Default::default()
                    });
                ap.target_name = p.name.clone();
                ap.object_name = store.object(&p.object).map(|o| o.name).unwrap_or_default();
                ap.at = now();
                ap.before = serde_json::to_value(old).unwrap_or_default();
                ap.after = serde_json::to_value(&p).unwrap_or_default();
                ap.test = None;
                store.save_approval(&ap).map_err(|e| (-32603, e))?;
                return Ok(json!({ "approval": ap, "property": self.ai_view(&draft, true) }));
            }
        }
        p.updated_at = now();
        store
            .put(Docs::AiProperties, &p.id.clone(), &p)
            .map_err(|e| (-32603, e))?;
        if old.is_none() && p.run == "new" {
            self.start_ai_run(&p.id, false);
        }
        Ok(self.ai_view(&p, true))
    }

    fn start_ai_run(self: &Arc<Self>, id: &str, all: bool) -> bool {
        let key = format!("ai:{id}");
        let target = id.to_string();
        let k2 = key.clone();
        self.start_job(key, "ai_run", id, 0, move |app| {
            match app.run_ai(&k2, &target, all) {
                Ok(n) if n > 0 => {
                    let name = app
                        .store()
                        .ai_property(&target)
                        .map(|p| p.name)
                        .unwrap_or_default();
                    app.host.notice(
                        "notice.ai_done",
                        json!({ "name": name, "count": n }),
                        "info",
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("ai {target}: {e}");
                    if let Some(mut p) = app.store().ai_property(&target) {
                        p.error = Some(e);
                        let _ = app.store().put(Docs::AiProperties, &target, &p);
                    }
                    app.host.notice("notice.ai_failed", json!({}), "error");
                }
            }
        })
    }

    fn model_rows(
        &self,
        p: &AiProperty,
        rows: &[(String, String)],
    ) -> Result<Vec<(String, String, f64)>, String> {
        let store = self.store();
        let examples: Vec<(String, String)> = store
            .ai_examples(&p.id, 10)
            .into_iter()
            .filter_map(|v| Some((v.input?, v.fixed?)))
            .collect();
        let model = if p.model.is_empty() || p.model == "auto" {
            self.model()
        } else {
            p.model.clone()
        };
        let value = self.host.model_json(
            &model,
            &ai::system_prompt(p, &self.lang()),
            &ai::input(rows, &examples),
            &ai::schema(p),
            180,
        )?;
        Ok(ai::parse(p, rows, &value))
    }

    /// Fills values for records that have none (all records when `all`, but never over a person's feedback).
    fn run_ai(&self, job: &str, id: &str, all: bool) -> Result<usize, String> {
        let store = self.store();
        let p = store.ai_property(id).ok_or("error.not_found")?;
        let object = store.object(&p.object).ok_or("error.no_object")?;
        let engine = self.engine_for_object(&object);
        let mut rows = engine.ai_inputs(&object, &p.inputs, &p.id, all, 5000)?;
        if all {
            let kept: std::collections::HashSet<String> = store
                .ai_values(&p.id, None)
                .into_iter()
                .filter(|v| v.feedback.is_some())
                .map(|v| v.key)
                .collect();
            rows.retain(|r| !kept.contains(&r.0));
        }
        self.set_job(job, 0, rows.len());
        let mut done = 0;
        let mut low = Vec::new();
        for chunk in rows.chunks(ai::BATCH) {
            let results = self.model_rows(&p, chunk)?;
            let inputs: HashMap<&str, &str> = chunk
                .iter()
                .map(|(k, i)| (k.as_str(), i.as_str()))
                .collect();
            for (key, value, conf) in results {
                let input = inputs.get(key.as_str()).copied().unwrap_or_default();
                store.ai_save(&p.id, &key, &value, conf, input)?;
                if conf < p.threshold && !p.allowed().is_empty() {
                    low.push(json!({ "key": key, "input": clip(input, 400), "after": value, "confidence": conf }));
                }
                done += 1;
            }
            self.set_job(job, done, rows.len());
        }
        if !low.is_empty() {
            let mut ap = store
                .pending_approval("low_confidence", &p.id)
                .unwrap_or(Approval {
                    id: new_id(),
                    kind: "low_confidence".into(),
                    target: p.id.clone(),
                    requested_by: "model".into(),
                    status: "pending".into(),
                    ..Default::default()
                });
            ap.target_name = p.name.clone();
            ap.object_name = object.name.clone();
            ap.at = now();
            let have: std::collections::HashSet<String> = ap
                .items
                .iter()
                .filter_map(|i| i["key"].as_str().map(String::from))
                .collect();
            ap.items.extend(
                low.into_iter()
                    .filter(|i| !have.contains(i["key"].as_str().unwrap_or_default())),
            );
            ap.items.truncate(500);
            store.save_approval(&ap)?;
        }
        let mut latest = store.ai_property(id).unwrap_or(p);
        latest.last_run_at = Some(now());
        latest.error = None;
        store.put(Docs::AiProperties, id, &latest)?;
        Ok(done)
    }

    /// Runs a definition (the pending draft, a draft in the arguments, or the saved one) on records that have
    /// feedback and compares: `{ count, before, after, changed, rerun }`.
    fn start_ai_test(self: &Arc<Self>, id: &str, a: &Value) -> Rpc {
        let store = self.store();
        let saved = store.ai_property(id).ok_or(user("error.not_found"))?;
        let draft = if a["draft"].is_object() {
            let mut d = a["draft"].clone();
            d["id"] = json!(id);
            d["object"] = json!(saved.object);
            self.clean_ai(&d)?
        } else if let Some(ap) = store.pending_approval("criteria_change", id) {
            serde_json::from_value(ap.after).unwrap_or(saved.clone())
        } else {
            saved.clone()
        };
        let limit = a["limit"].as_u64().unwrap_or(100).clamp(10, 500) as usize;
        let key = format!("test:{id}");
        let k2 = key.clone();
        let target = id.to_string();
        let started = self.start_job(key, "ai_test", id, 0, move |app| {
            let r = app.run_ai_test(&k2, &draft, limit);
            let store = app.store();
            let result = match r {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("ai test {target}: {e}");
                    json!({ "error": e, "at": now() })
                }
            };
            if let Some(mut p) = store.ai_property(&target) {
                p.last_test = Some(result.clone());
                let _ = store.put(Docs::AiProperties, &target, &p);
            }
            if let Some(mut ap) = store.pending_approval("criteria_change", &target) {
                ap.test = Some(result);
                let _ = store.save_approval(&ap);
            }
        });
        Ok(json!({ "started": started }))
    }

    fn run_ai_test(&self, job: &str, draft: &AiProperty, limit: usize) -> Result<Value, String> {
        let store = self.store();
        let mut sample: Vec<crate::data::store::AiValue> = store
            .ai_values(&draft.id, None)
            .into_iter()
            .filter(|v| v.feedback.is_some() && v.input.is_some())
            .collect();
        let with_feedback = sample.len().min(limit);
        if sample.len() < limit {
            sample.extend(
                store
                    .ai_values(&draft.id, None)
                    .into_iter()
                    .filter(|v| v.feedback.is_none() && v.input.is_some())
                    .take(limit - sample.len()),
            );
        }
        sample.truncate(limit);
        if sample.is_empty() {
            return Err("error.no_sample".into());
        }
        let rows: Vec<(String, String)> = sample
            .iter()
            .map(|v| (v.key.clone(), v.input.clone().unwrap_or_default()))
            .collect();
        self.set_job(job, 0, rows.len());
        let mut out: HashMap<String, String> = HashMap::new();
        for (n, chunk) in rows.chunks(ai::BATCH).enumerate() {
            for (k, v, _) in self.model_rows(draft, chunk)? {
                out.insert(k, v);
            }
            self.set_job(job, ((n + 1) * ai::BATCH).min(rows.len()), rows.len());
        }
        let judged: Vec<&crate::data::store::AiValue> =
            sample.iter().filter(|v| v.feedback.is_some()).collect();
        let truth = |v: &crate::data::store::AiValue| {
            v.fixed.clone().or(v.value.clone()).unwrap_or_default()
        };
        let before = judged
            .iter()
            .filter(|v| v.feedback.as_deref() == Some("ok"))
            .count();
        let after = judged
            .iter()
            .filter(|v| out.get(&v.key).is_some_and(|x| *x == truth(v)))
            .count();
        let changed = sample
            .iter()
            .filter(|v| {
                out.get(&v.key)
                    .is_some_and(|x| Some(x.as_str()) != v.value.as_deref())
            })
            .count();
        let pct = |n: usize| {
            if judged.is_empty() {
                Value::Null
            } else {
                json!((n as f64 / judged.len() as f64 * 1000.0).round() / 10.0)
            }
        };
        let (values, _, _) = store.ai_counts(&draft.id);
        Ok(
            json!({ "count": sample.len(), "with_feedback": with_feedback, "before": pct(before), "after": pct(after), "changed": changed, "rerun": values, "at": now() }),
        )
    }

    fn ai_results(&self, id: &str, a: &Value) -> Rpc {
        let store = self.store();
        let p = store.ai_property(id).ok_or(user("error.not_found"))?;
        let filter = s(a, "filter");
        let all = store.ai_values(&p.id, None);
        let rows: Vec<&crate::data::store::AiValue> = all
            .iter()
            .filter(|v| match filter.as_str() {
                "wrong" | "fixed" => v.feedback.as_deref() == Some("fixed"),
                "unchecked" => v.feedback.is_none(),
                "low" => v.confidence.is_some_and(|c| c < p.threshold) && v.feedback.is_none(),
                _ => true,
            })
            .collect();
        let limit = a["limit"].as_u64().unwrap_or(50).clamp(1, 500) as usize;
        let offset = a["offset"].as_u64().unwrap_or(0) as usize;
        let (_, ok, fixed) = store.ai_counts(&p.id);
        Ok(json!({
            "property": p.id, "kind": p.kind, "allowed": p.allowed(),
            "total": rows.len(),
            "accuracy": if ok + fixed > 0 { json!(ok as f64 / (ok + fixed) as f64 * 100.0) } else { Value::Null },
            "feedback": ok + fixed,
            "rows": rows.iter().skip(offset).take(limit).map(|v| json!({
                "key": v.key, "input": v.input.as_deref().map(|i| clip(i, 600)), "value": v.value, "confidence": v.confidence,
                "feedback": v.feedback, "fixed": v.fixed, "approved": v.approved, "at": v.at,
            })).collect::<Vec<_>>(),
        }))
    }

    fn feedback(&self, a: &Value) -> Rpc {
        let store = self.store();
        let prop = opt(a, "property")
            .or_else(|| opt(a, "id"))
            .unwrap_or_default();
        let p = store.ai_property(&prop).ok_or(user("error.not_found"))?;
        let key = s(a, "key");
        let v = store.ai_value(&p.id, &key).ok_or(user("error.not_found"))?;
        match s(a, "verdict").as_str() {
            "ok" => {
                store
                    .ai_feedback(&p.id, &key, Some("ok"), None, false)
                    .map_err(|e| (-32603, e))?;
                self.drop_fix_item(&store, &p.id, &key);
            }
            "fixed" => {
                let value = s(a, "value");
                let allowed = p.allowed();
                if value.is_empty() || (!allowed.is_empty() && !allowed.contains(&value)) {
                    return Err(user("error.bad_value"));
                }
                store
                    .ai_feedback(&p.id, &key, Some("fixed"), Some(&value), false)
                    .map_err(|e| (-32603, e))?;
                let mut ap = store
                    .pending_approval("fixed_value", &p.id)
                    .unwrap_or(Approval {
                        id: new_id(),
                        kind: "fixed_value".into(),
                        target: p.id.clone(),
                        requested_by: "feedback".into(),
                        status: "pending".into(),
                        ..Default::default()
                    });
                ap.target_name = p.name.clone();
                ap.object_name = store.object(&p.object).map(|o| o.name).unwrap_or_default();
                ap.at = now();
                ap.items.retain(|i| i["key"].as_str() != Some(&key));
                ap.items.push(json!({ "key": key, "input": v.input.as_deref().map(|i| clip(i, 400)), "before": v.value, "after": value, "confidence": v.confidence }));
                store.save_approval(&ap).map_err(|e| (-32603, e))?;
            }
            "clear" => {
                store
                    .ai_feedback(&p.id, &key, None, None, false)
                    .map_err(|e| (-32603, e))?;
                self.drop_fix_item(&store, &p.id, &key);
            }
            _ => return Err(user("error.bad_value")),
        }
        let v = store.ai_value(&p.id, &key).ok_or(user("error.not_found"))?;
        Ok(
            json!({ "key": v.key, "value": v.value, "feedback": v.feedback, "fixed": v.fixed, "confidence": v.confidence }),
        )
    }

    fn drop_fix_item(&self, store: &Store, prop: &str, key: &str) {
        if let Some(mut ap) = store.pending_approval("fixed_value", prop) {
            ap.items.retain(|i| i["key"].as_str() != Some(key));
            if ap.items.is_empty() {
                ap.status = "rejected".into();
                ap.decided_at = Some(now());
            }
            let _ = store.save_approval(&ap);
        }
    }

    fn decide(self: &Arc<Self>, id: &str, approve: bool, a: &Value) -> Rpc {
        let store = self.store();
        let mut ap = store.approval(id).ok_or(user("error.not_found"))?;
        if ap.status != "pending" {
            return Err(user("error.decided"));
        }
        let keys: Vec<String> = ap
            .items
            .iter()
            .filter_map(|i| i["key"].as_str().map(String::from))
            .collect();
        match (ap.kind.as_str(), approve) {
            ("low_confidence", true) => {
                for k in &keys {
                    if store
                        .ai_value(&ap.target, k)
                        .is_some_and(|v| v.feedback.is_none())
                    {
                        let _ = store.ai_feedback(&ap.target, k, Some("ok"), None, false);
                    }
                }
            }
            ("low_confidence", false) => {
                let unchecked: Vec<String> = keys
                    .iter()
                    .filter(|k| {
                        store
                            .ai_value(&ap.target, k)
                            .is_some_and(|v| v.feedback.is_none())
                    })
                    .cloned()
                    .collect();
                let _ = store.ai_delete(&ap.target, Some(&unchecked));
            }
            ("fixed_value", true) => {
                for k in &keys {
                    if let Some(v) = store
                        .ai_value(&ap.target, k)
                        .filter(|v| v.feedback.as_deref() == Some("fixed"))
                    {
                        let _ = store.ai_feedback(
                            &ap.target,
                            k,
                            Some("fixed"),
                            v.fixed.as_deref(),
                            true,
                        );
                    }
                }
            }
            ("fixed_value", false) => {
                for k in &keys {
                    if store
                        .ai_value(&ap.target, k)
                        .is_some_and(|v| v.feedback.as_deref() == Some("fixed") && !v.approved)
                    {
                        let _ = store.ai_feedback(&ap.target, k, None, None, false);
                    }
                }
            }
            ("criteria_change", true) => {
                let mut p: AiProperty = serde_json::from_value(ap.after.clone())
                    .map_err(|_| user("error.bad_property"))?;
                if let Some(cur) = store.ai_property(&ap.target) {
                    p.name = cur.name;
                    p.run = cur.run;
                    p.time = cur.time;
                    p.model = cur.model;
                    p.group = cur.group;
                    p.threshold = cur.threshold;
                    p.last_run_at = cur.last_run_at;
                    p.last_test = cur.last_test;
                }
                p.updated_at = now();
                store
                    .put(Docs::AiProperties, &p.id.clone(), &p)
                    .map_err(|e| (-32603, e))?;
                // Values made with the old definition are made again; values a person set stay.
                let stale: Vec<String> = store
                    .ai_values(&p.id, None)
                    .into_iter()
                    .filter(|v| v.feedback.as_deref() != Some("fixed"))
                    .map(|v| v.key)
                    .collect();
                let _ = store.ai_delete(&p.id, Some(&stale));
                if p.run != "manual" {
                    self.start_ai_run(&p.id, false);
                }
            }
            ("metric_change", true) => {
                let m = self.clean_metric(&ap.after)?;
                store
                    .put(Docs::Metrics, &m.id.clone(), &m)
                    .map_err(|e| (-32603, e))?;
            }
            _ => {}
        }
        ap.status = if approve {
            "approved".into()
        } else {
            "rejected".into()
        };
        ap.decided_at = Some(now());
        ap.note = clip(&s(a, "note"), 500);
        store.save_approval(&ap).map_err(|e| (-32603, e))?;
        Ok(json!({ "approval": ap }))
    }

    // ---------- schedule ----------

    fn tick(self: &Arc<Self>) {
        let store = self.store();
        let today = Local::now().format("%Y-%m-%d").to_string();
        let due = |time: &str, last: Option<String>| {
            let at = NaiveTime::parse_from_str(time, "%H:%M")
                .unwrap_or_else(|_| NaiveTime::from_hms_opt(6, 0, 0).expect("valid time"));
            last.as_deref() != Some(today.as_str()) && Local::now().time() >= at
        };
        for src in store
            .sources()
            .into_iter()
            .filter(|s| s.schedule == "daily" && s.status != "syncing")
        {
            let key = format!("auto:{}", src.id);
            let last = store
                .kv_get(&key)
                .and_then(|v| v.as_str().map(String::from));
            if due(&src.time, last) && self.start_sync(&src.id) {
                let _ = store.kv_put(&key, &json!(today));
            }
        }
        for mut p in store
            .ai_properties()
            .into_iter()
            .filter(|p| p.run == "daily")
        {
            if due(&p.time, p.last_run_date.clone()) && self.start_ai_run(&p.id, false) {
                p.last_run_date = Some(today.clone());
                let _ = store.put(Docs::AiProperties, &p.id.clone(), &p);
            }
        }
    }
}
