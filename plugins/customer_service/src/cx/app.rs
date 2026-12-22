//! Host JSON-RPC of the CX section: help desk connections, the inquiry template, VOC, agents, staffing,
//! quality checks and the overview questions. Background work (syncs, AI properties, checks) runs on `tick`.
use crate::board::period::{self, Range};
use crate::cx::analysis;
use crate::cx::connect::{self, Creds, Http};
use crate::cx::metrics::{self, Kpis, Scope, change_pct, opt_change};
use crate::cx::model::*;
use crate::cx::store::{AI_FIELDS, Store};
use crate::cx::tasks::{self as auto, TaskRule};
use crate::cx::util::{csv_cell, mask_email, mask_name, mask_phone, now_local};
use crate::cx::{ai, csvin, template};
use crate::link::Link;
use crate::rpc::{NOT_FOUND, Rpc, lock, opt, s, user};
use crate::text::Texts;
use crate::util::{clip, new_id, now, write_atomic};
use chrono::{Local, NaiveDate};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

#[path = "app_tasks.rs"]
mod app_tasks;

pub const METHODS: [&str; 54] = [
    "inbox",
    "task",
    "save_task",
    "task_action",
    "retry_ai",
    "task_rules",
    "save_task_rules",
    "auto_tasks",
    "set_me",
    "run_tasks",
    "overview",
    "settings",
    "save_settings",
    "connectors",
    "save_connector",
    "sync",
    "disconnect",
    "runs",
    "import_csv",
    "import_orders",
    "people",
    "save_person",
    "link_account",
    "merge_person",
    "kpis",
    "voc",
    "tickets",
    "ticket",
    "fix_ai",
    "keywords",
    "agents",
    "staffing",
    "qa_criteria",
    "save_qa_criteria",
    "run_qa",
    "edit_qa",
    "summary",
    "marks",
    "save_mark",
    "delete_mark",
    "export",
    "types",
    "save_types",
    "suggest_types",
    "classify",
    "alert_facts",
    "report_lines",
    "periods",
    "template",
    "remove_tickets",
    "jobs",
    "agent_tickets",
    "compare",
    "orders",
];

/// The secret settings each connection reads.
pub fn secret_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "channeltalk" => &["channeltalk_access_key", "channeltalk_access_secret"],
        "zendesk" => &["zendesk_token"],
        "freshdesk" => &["freshdesk_key"],
        _ => &[],
    }
}

/// Structured model calls. The app answers them through `host.model_json`; tests answer with fixed JSON.
pub trait Model: Send + Sync {
    fn json(&self, system: &str, input: &Value, schema: &Value) -> Result<Value, String>;
}

/// App RPCs over `host.call` (`app.capture`, `app.update`, `app.move`). Tests answer with a fake.
pub trait TaskHost: Send + Sync {
    fn call(&self, method: &str, args: Value) -> Result<Value, String>;
}

struct HostModel<'a> {
    host: &'a Link,
    model: String,
}

impl HostModel<'_> {
    fn json(&self, system: &str, input: &Value, schema: &Value) -> Result<Value, String> {
        self.host
            .model_json(&self.model, system, input, schema, 120)
    }
}

#[derive(Clone, Default)]
struct Env {
    dir: PathBuf,
    data: PathBuf,
    db: PathBuf,
    lang: String,
    config: Value,
}

pub struct App {
    pub host: Link,
    env: RwLock<Env>,
    texts: RwLock<Texts>,
    model: RwLock<Option<Arc<dyn Model>>>,
    http: RwLock<Option<Arc<dyn Http + Send + Sync>>>,
    secrets: RwLock<Option<HashMap<String, String>>>,
    syncing: Mutex<HashSet<String>>,
    working: AtomicBool,
    last_rederive: Mutex<Option<chrono::NaiveDateTime>>,
    task_host: RwLock<Option<Arc<dyn TaskHost>>>,
    docs_hook: RwLock<Option<app_tasks::DocsHook>>,
    /// One pass at a time over the plugin's list, the drafts and the app's tasks.
    linking: Mutex<()>,
    drafting: Mutex<()>,
    tasking: Mutex<()>,
    checked: std::sync::atomic::AtomicUsize,
}

/// The model's trouble, kept so the screens can show it and the next pass knows when to try again.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct AiState {
    error: Option<String>,
    next_at: Option<String>,
    streak: u32,
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn range_json(r: &Range) -> Value {
    json!({ "from": r.start_ymd(), "to": r.end_ymd(), "days": r.days() })
}

/// The screen's period: a preset (or custom dates) and the previous period of the same length.
pub fn period_of(a: &Value, today: NaiveDate) -> (Range, Range) {
    let grain = a["grain"]
        .as_str()
        .filter(|g| period::GRAINS.contains(g))
        .unwrap_or("day");
    let r = period::resolve(
        a["preset"]
            .as_str()
            .unwrap_or(period::default_preset(grain)),
        a["from"].as_str().unwrap_or_default(),
        a["to"].as_str().unwrap_or_default(),
        grain,
        today,
    );
    let prev = r
        .compare(a["compare"].as_str().unwrap_or("previous"))
        .unwrap_or_else(|| r.previous());
    (r, prev)
}

pub fn scope_of(a: &Value, r: &Range) -> Scope {
    let mut sc = Scope::period(&r.start_ymd(), &r.end_ymd());
    sc.channel = opt(a, "channel").filter(|c| CHANNELS.contains(&c.as_str()));
    sc.person = opt(a, "person");
    sc.affiliation =
        opt(a, "affiliation").filter(|x| ["inhouse", "outsource"].contains(&x.as_str()));
    sc.angry_only = a["angry_only"].as_bool().unwrap_or(false);
    sc.inbound_only = a["inbound_only"].as_bool().unwrap_or(false);
    sc.product = opt(a, "product");
    sc.keyword = opt(a, "keyword");
    sc.in_text = a["in_text"].as_bool().unwrap_or(false);
    for pair in a["types"].as_array().into_iter().flatten() {
        if let (Some(ax), Some(v)) = (pair[0].as_str(), pair[1].as_str())
            && AXES.contains(&ax)
        {
            sc.types.push((ax.into(), v.into()));
        }
    }
    sc
}

fn with_dates(sc: &Scope, r: &Range) -> Scope {
    let mut x = sc.clone();
    x.from = r.start_ymd();
    x.to = r.end_ymd();
    x
}

/// Why a period is not compared with the one before: `in_progress` (it has not ended) or `partial` (the data
/// starts inside it or the one before). Empty when both are whole.
pub fn cmp_tag(conn: &rusqlite::Connection, r: &Range, p: &Range) -> &'static str {
    if r.to >= today() {
        return "in_progress";
    }
    let first: Option<String> = conn
        .query_row(
            "SELECT min(substr(created_at, 1, 10)) FROM cx_tickets",
            [],
            |x| x.get(0),
        )
        .ok()
        .flatten();
    match first {
        Some(f) if p.start_ymd() < f || r.start_ymd() < f => "partial",
        _ => "",
    }
}

fn gated(tag: &str, v: Value) -> Value {
    if tag.is_empty() { v } else { json!({}) }
}

fn deltas(cur: &Kpis, prev: &Kpis) -> Value {
    json!({
        "inbound": change_pct(cur.inbound as f64, prev.inbound as f64),
        "outbound": change_pct(cur.outbound as f64, prev.outbound as f64),
        "answer_rate": opt_change(cur.answer_rate, prev.answer_rate),
        "frt": opt_change(cur.frt, prev.frt), "handle": opt_change(cur.handle, prev.handle),
        "resolve": opt_change(cur.resolve, prev.resolve), "cost": opt_change(cur.cost, prev.cost),
        "csat": opt_change(cur.csat, prev.csat), "angry_rate": opt_change(cur.angry_rate, prev.angry_rate),
        "recontact_rate": opt_change(cur.recontact_rate, prev.recontact_rate), "sla_rate": opt_change(cur.sla_rate, prev.sla_rate),
    })
}

fn internal(e: String) -> (i64, String) {
    if e.starts_with("error.") {
        user(e)
    } else {
        (-32603, e)
    }
}

impl App {
    pub fn new(host: Link) -> Self {
        App {
            host,
            env: RwLock::new(Env::default()),
            texts: RwLock::new(Texts::default()),
            model: RwLock::new(None),
            http: RwLock::new(None),
            secrets: RwLock::new(None),
            syncing: Mutex::new(HashSet::new()),
            working: AtomicBool::new(false),
            last_rederive: Mutex::new(None),
            task_host: RwLock::new(None),
            docs_hook: RwLock::new(None),
            linking: Mutex::new(()),
            drafting: Mutex::new(()),
            tasking: Mutex::new(()),
            checked: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    pub fn with_fakes(
        host: Link,
        model: Option<Arc<dyn Model>>,
        http: Option<Arc<dyn Http + Send + Sync>>,
        secrets: HashMap<String, String>,
    ) -> Self {
        let a = App::new(host);
        *a.model.write().unwrap() = model;
        *a.http.write().unwrap() = http;
        *a.secrets.write().unwrap() = Some(secrets);
        a
    }

    #[cfg(test)]
    pub fn set_task_host(&self, h: Arc<dyn TaskHost>) {
        *self.task_host.write().unwrap() = Some(h);
    }

    fn app_call(&self, method: &str, args: Value) -> Result<Value, String> {
        if let Some(h) = self
            .task_host
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return h.call(method, args);
        }
        self.host.app(method, args)
    }

    fn env(&self) -> Env {
        self.env.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn store(&self) -> Store {
        let e = self.env();
        Store::new(&e.data, &e.db)
    }

    fn data_store(&self) -> crate::data::store::Store {
        let e = self.env();
        crate::data::store::Store::new(&e.data, &e.db)
    }

    fn lang(&self) -> String {
        self.env().lang
    }

    fn texts(&self) -> Texts {
        self.texts.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn t(&self, key: &str, vars: &[(&str, String)]) -> String {
        self.texts().t(&self.lang(), key, vars)
    }

    fn model_json(&self, system: &str, input: &Value, schema: &Value) -> Result<Value, String> {
        if let Some(m) = self.model.read().unwrap_or_else(|e| e.into_inner()).clone() {
            return m.json(system, input, schema);
        }
        let model = self.env().config["model"]
            .as_str()
            .unwrap_or("auto")
            .to_string();
        HostModel {
            host: &self.host,
            model,
        }
        .json(system, input, schema)
    }

    fn secret(&self, key: &str) -> Option<String> {
        if let Some(map) = self
            .secrets
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return map.get(key).cloned().filter(|v| !v.trim().is_empty());
        }
        self.host.secret(key)
    }

    fn http(&self) -> Arc<dyn Http + Send + Sync> {
        self.http
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| Arc::new(connect::Real))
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
        let env = self.env();
        std::fs::create_dir_all(&env.data).map_err(|e| (-32603, e.to_string()))?;
        self.store()
            .conn()
            .map_err(|e| (-32603, format!("storage: {e}")))?;
        *self.texts.write().unwrap_or_else(|e| e.into_inner()) = Texts::load(&env.dir, "cx");
        self.upgrade_rules();
        let store = self.store();
        store.fail_open_runs();
        for kind in CONNECTORS {
            let mut c = store.connector(kind);
            if c.status == "syncing" && c.next_at.is_none() {
                c.status = "error".into();
                c.error = Some("error.interrupted".into());
                let _ = store.put_connector(&c);
            }
        }
        let _ = template::ensure(&self.data_store(), &self.texts(), &env.lang);
        Ok(Value::Null)
    }

    pub fn call(self: &Arc<Self>, method: &str, a: &Value) -> Rpc {
        let store = self.store();
        match method {
            "overview" => Ok(self.overview()),
            "inbox" => self.inbox(a),
            "task" => self.inbox_task(&s(a, "ticket")),
            "save_task" => self.save_task(a),
            "task_action" => self.task_action(a),
            "retry_ai" => {
                store.clear_ai_tries(None).map_err(internal)?;
                self.clear_ai_state();
                let n = self.classify(30).map_err(internal)?;
                self.sync_links();
                Ok(json!({ "done": n, "ai": self.ai_view() }))
            }
            "task_rules" => Ok(self.task_rules_view()),
            "save_task_rules" => self.save_task_rules(a),
            "auto_tasks" => Ok(self.auto_tasks(a)),
            "set_me" => {
                let id = s(a, "person");
                if !id.is_empty() && !store.people().iter().any(|p| p.id == id) {
                    return Err(user("error.bad_person"));
                }
                store
                    .put_kv("cx.me", &id)
                    .map_err(|_| user("error.storage"))?;
                Ok(json!({ "me": id }))
            }
            "run_tasks" => {
                self.sync_tasks();
                Ok(self.auto_tasks(a))
            }
            "periods" => {
                let (r, p) = period_of(a, today());
                Ok(json!({ "range": range_json(&r), "prev": range_json(&p) }))
            }
            "settings" => Ok(json!(store.settings())),
            "save_settings" => self.save_settings(a),
            "connectors" => Ok(
                json!({ "connectors": CONNECTORS.iter().map(|k| self.connector_view(k)).collect::<Vec<_>>() }),
            ),
            "save_connector" => self.save_connector(a),
            "sync" => self.start_sync(&s(a, "kind"), true),
            "disconnect" => {
                let kind = s(a, "kind");
                if !CONNECTORS.contains(&kind.as_str()) {
                    return Err(user("error.bad_kind"));
                }
                let mut c = store.connector(&kind);
                c.enabled = false;
                c.status = "idle".into();
                c.cursor = Value::Null;
                c.next_at = None;
                c.error = None;
                store.put_connector(&c).map_err(internal)?;
                Ok(self.connector_view(&kind))
            }
            "runs" => Ok(
                json!({ "runs": store.runs(&s(a, "kind"), a["limit"].as_i64().unwrap_or(10).clamp(1, 100)) }),
            ),
            "import_csv" => self.import_csv(a),
            "import_orders" => self.import_orders(a),
            "orders" => Ok(json!({ "orders": store.order_count() })),
            "people" => Ok(
                json!({ "people": store.people(), "accounts": store.accounts(), "me": store.kv::<String>("cx.me") }),
            ),
            "save_person" => {
                let mut p: Person = serde_json::from_value(a["person"].clone())
                    .map_err(|_| user("error.bad_person"))?;
                p.name = clip(&p.name, 80);
                if p.name.is_empty() {
                    return Err(user("error.need_name"));
                }
                if !["inhouse", "outsource"].contains(&p.affiliation.as_str()) {
                    p.affiliation = "inhouse".into();
                }
                p.vendor = clip(&p.vendor, 80);
                if p.id.is_empty() {
                    p.id = new_id();
                }
                store.save_person(&p).map_err(internal)?;
                Ok(json!(p))
            }
            "link_account" => {
                let kind = opt(a, "kind")
                    .filter(|k| ["agent", "bot", "system"].contains(&k.as_str()))
                    .unwrap_or_else(|| "agent".into());
                store
                    .link_account(
                        &s(a, "account"),
                        &s(a, "person"),
                        &kind,
                        a["excluded"].as_bool().unwrap_or(false),
                    )
                    .map_err(internal)?;
                self.rederive_people()?;
                Ok(json!({ "ok": true }))
            }
            "merge_person" => {
                let (from, into) = (s(a, "from"), s(a, "into"));
                if from.is_empty() || into.is_empty() || from == into {
                    return Err(user("error.bad_person"));
                }
                store.merge_person(&from, &into).map_err(internal)?;
                self.rederive_people()?;
                Ok(json!({ "ok": true }))
            }
            "kpis" => self.kpis(a),
            "voc" => self.voc(a),
            "tickets" | "agent_tickets" => self.tickets(a),
            "ticket" => self.ticket(&s(a, "id")),
            "fix_ai" => self.fix_ai(a),
            "keywords" | "compare" => self.keywords(a),
            "agents" => self.agents(a),
            "staffing" => self.staffing(a),
            "qa_criteria" => Ok(self.qa_view()),
            "save_qa_criteria" => self.save_qa(a),
            "run_qa" => self.run_qa(a),
            "edit_qa" => self.edit_qa(a),
            "summary" => self.summary(a),
            "marks" => Ok(
                json!({ "marks": store.marks(&opt(a, "axis").unwrap_or_else(|| "q_type".into())) }),
            ),
            "save_mark" => {
                let day = s(a, "day");
                if period::parse(&day).is_none() || s(a, "value").is_empty() {
                    return Err(user("error.bad_mark"));
                }
                let id = store
                    .save_mark(
                        &opt(a, "axis").unwrap_or_else(|| "q_type".into()),
                        &s(a, "value"),
                        &day,
                        &clip(&s(a, "note"), 120),
                    )
                    .map_err(internal)?;
                Ok(json!({ "id": id }))
            }
            "delete_mark" => {
                store.delete_mark(&s(a, "id")).map_err(internal)?;
                Ok(json!({ "ok": true }))
            }
            "export" => self.export(a),
            "types" => Ok(json!(store.types())),
            "save_types" => self.save_types(a),
            "suggest_types" => self.suggest_types().map(|t| json!(t)).map_err(internal),
            "classify" => {
                let n = self
                    .classify(a["limit"].as_u64().unwrap_or(20) as usize)
                    .map_err(internal)?;
                Ok(json!({ "done": n }))
            }
            "alert_facts" => self.alert_facts(a),
            "report_lines" => self.report_lines(a),
            "template" => Ok(self.template_view()),
            "remove_tickets" => {
                let source = s(a, "source");
                if !["phone", "csv"].contains(&source.as_str()) {
                    return Err(user("error.bad_kind"));
                }
                let conn = store.conn().map_err(internal)?;
                let ids: Vec<String> = {
                    let mut st = conn
                        .prepare("SELECT id FROM cx_tickets WHERE source = ?")
                        .map_err(|e| internal(e.to_string()))?;
                    st.query_map([&source], |r| r.get(0))
                        .map_err(|e| internal(e.to_string()))?
                        .flatten()
                        .collect()
                };
                store.delete_tickets(&ids).map_err(internal)?;
                Ok(json!({ "removed": ids.len() }))
            }
            "jobs" => Ok(
                json!({ "syncing": lock(&self.syncing).iter().cloned().collect::<Vec<_>>(), "working": self.working.load(Ordering::SeqCst) }),
            ),
            _ => Err((NOT_FOUND, format!("method not found: cx.{method}"))),
        }
    }

    // ---------- overview and settings ----------

    fn connector_view(&self, kind: &str) -> Value {
        let store = self.store();
        let c = store.connector(kind);
        let secrets: Vec<Value> = secret_keys(kind)
            .iter()
            .map(|k| json!({ "key": k, "set": self.secret(k).is_some() }))
            .collect();
        json!({
            "kind": kind, "enabled": c.enabled, "domain": c.domain, "email": c.email, "schedule": c.schedule,
            "first_days": c.first_days, "status": c.status, "error": c.error, "next_at": c.next_at, "synced_at": c.synced_at,
            "tickets": store.count_by_source(kind), "secrets": secrets,
            "running": lock(&self.syncing).contains(kind),
            "soon": kind == "zendesk" && c.added_at.is_empty(),
            "runs": store.runs(kind, 5),
        })
    }

    fn overview(&self) -> Value {
        let store = self.store();
        let types = store.types();
        let qa = store.qa_criteria();
        let sources: Vec<Value> = ["phone", "csv"]
            .iter()
            .map(|k| json!({ "source": k, "tickets": store.count_by_source(k) }))
            .collect();
        json!({
            "tickets": store.ticket_count(), "people": store.people().len(), "orders": store.order_count(),
            "connectors": CONNECTORS.iter().map(|k| self.connector_view(k)).collect::<Vec<_>>(),
            "files": sources, "settings": store.settings(), "types": types,
            "qa": { "version": qa.version, "items": qa.items.len() },
            "ai": self.ai_view(), "flow": self.flow(),
            "today": period::ymd(today()),
            "angry_alert": self.angry_alert_on(),
        })
    }

    /// How far the model has read, what it gave up on and why it stopped.
    fn ai_view(&self) -> Value {
        let store = self.store();
        let (done, total) = store
            .conn()
            .ok()
            .and_then(|c| {
                c.query_row(
                    "SELECT (SELECT count(*) FROM cx_ai WHERE at <> ''), (SELECT count(*) FROM cx_tickets WHERE body <> '')",
                    [],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                )
                .ok()
            })
            .unwrap_or((0, 0));
        let st: AiState = store.kv("cx.ai_state");
        json!({ "done": done, "total": total, "failed": store.ai_failures(), "error": st.error, "next_at": st.next_at })
    }

    /// Conversations that came in today and how far each step got.
    fn flow(&self) -> Value {
        let day = period::ymd(today());
        self.store()
            .conn()
            .ok()
            .and_then(|c| {
                c.query_row(
                    "SELECT count(*), coalesce(sum(coalesce(a.q_type, '') <> ''), 0), coalesce(sum(l.ticket IS NOT NULL), 0), \
coalesce(sum(t.answered), 0), coalesce(sum(coalesce(l.closed, t.close_eff IS NOT NULL)), 0) \
FROM cx_tickets t LEFT JOIN cx_ai a ON a.ticket = t.id LEFT JOIN cx_task_links l ON l.ticket = t.id \
WHERE t.inbound = 1 AND t.created_at >= ?1",
                    [&day],
                    |r| {
                        Ok(json!({ "came": r.get::<_, i64>(0)?, "typed": r.get::<_, i64>(1)?, "tasks": r.get::<_, i64>(2)?,
                            "answered": r.get::<_, i64>(3)?, "done": r.get::<_, i64>(4)? }))
                    },
                )
                .ok()
            })
            .unwrap_or(Value::Null)
    }

    fn angry_alert_on(&self) -> bool {
        crate::alert::store::Store::new(&self.env().db)
            .rules()
            .iter()
            .any(|r| r.enabled && r.kind == "angry")
    }

    /// Whose conversations they are changed: minutes entered per agent move with them.
    fn rederive_people(&self) -> Result<(), (i64, String)> {
        let store = self.store();
        if !store.settings().person_minutes.is_empty() {
            store.rederive(now_local(), false).map_err(internal)?;
        }
        Ok(())
    }

    fn save_settings(&self, a: &Value) -> Rpc {
        let store = self.store();
        let mut cur = serde_json::to_value(store.settings()).unwrap_or_default();
        if let (Some(m), Some(patch)) = (cur.as_object_mut(), a["settings"].as_object()) {
            for (k, v) in patch {
                if m.contains_key(k) {
                    m.insert(k.clone(), v.clone());
                }
            }
        }
        let mut st: Settings =
            serde_json::from_value(cur).map_err(|_| user("error.bad_settings"))?;
        st.clean();
        store.put_kv("cx.settings", &st).map_err(internal)?;
        store.rederive(now_local(), false).map_err(internal)?;
        Ok(json!(st))
    }

    fn save_connector(&self, a: &Value) -> Rpc {
        let kind = s(a, "kind");
        if !CONNECTORS.contains(&kind.as_str()) {
            return Err(user("error.bad_kind"));
        }
        let store = self.store();
        let mut c = store.connector(&kind);
        // Zendesk stopped giving out API tokens: only a connection made before goes on.
        if kind == "zendesk" && c.added_at.is_empty() {
            return Err(user("error.not_ready"));
        }
        let domain = s(a, "domain")
            .trim_start_matches("https://")
            .trim_end_matches('/')
            .trim_end_matches(".zendesk.com")
            .trim_end_matches(".freshdesk.com")
            .to_lowercase();
        if kind != "channeltalk" {
            if domain.is_empty()
                || !domain
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
            {
                return Err(user("error.bad_domain"));
            }
            c.domain = domain;
        }
        if kind == "zendesk" {
            let email = s(a, "email");
            if !email.contains('@') {
                return Err(user("error.bad_email"));
            }
            c.email = clip(&email, 120);
        }
        if let Some(sc) = opt(a, "schedule") {
            if !SCHEDULES.contains(&sc.as_str()) {
                return Err(user("error.bad_schedule"));
            }
            c.schedule = sc;
        }
        if let Some(d) = a["first_days"].as_u64() {
            c.first_days = d.clamp(1, 730) as u32;
        }
        if a["enabled"].as_bool() == Some(true) {
            if secret_keys(&kind).iter().any(|k| self.secret(k).is_none()) {
                return Err(user("error.need_secret"));
            }
            if !c.enabled {
                c.cursor = Value::Null;
                c.next_at = None;
            }
            c.enabled = true;
            if c.status == "error" {
                c.next_at = None;
            }
            if c.added_at.is_empty() {
                c.added_at = now();
            }
        }
        store.put_connector(&c).map_err(internal)?;
        Ok(self.connector_view(&kind))
    }

    fn creds(&self, c: &Connector) -> Result<Creds, String> {
        let keys = secret_keys(&c.kind);
        let mut out = Creds {
            domain: c.domain.clone(),
            email: c.email.clone(),
            ..Default::default()
        };
        out.key = self.secret(keys[0]).ok_or("error.need_secret")?;
        if let Some(k) = keys.get(1) {
            out.secret = self.secret(k).ok_or("error.need_secret")?;
        }
        Ok(out)
    }

    /// Starts one sync of `kind` in the background. A sync already going is not started twice.
    fn start_sync(self: &Arc<Self>, kind: &str, manual: bool) -> Rpc {
        if !CONNECTORS.contains(&kind) {
            return Err(user("error.bad_kind"));
        }
        let store = self.store();
        let mut c = store.connector(kind);
        if !c.enabled {
            return Err(user("error.not_connected"));
        }
        let creds = self.creds(&c).map_err(user)?;
        if !lock(&self.syncing).insert(kind.to_string()) {
            return Ok(self.connector_view(kind));
        }
        if manual {
            c.next_at = None;
        }
        let app = self.clone();
        let kind = kind.to_string();
        let k2 = kind.clone();
        let mut work = move || {
            let store = app.store();
            let http = app.http();
            connect::run(
                &store,
                http.as_ref(),
                &creds,
                &mut c,
                manual,
                connect::PAGES_PER_RUN,
            );
            let _ = template::ensure(&app.data_store(), &app.texts(), &app.lang());
            lock(&app.syncing).remove(&k2);
            app.sync_tasks();
        };
        if cfg!(test) {
            work();
        } else {
            thread::spawn(work);
        }
        Ok(self.connector_view(&kind))
    }

    fn file_text(&self, a: &Value) -> Result<String, (i64, String)> {
        if let Some(t) = a["text"].as_str().filter(|t| !t.is_empty()) {
            return Ok(t.to_string());
        }
        let root = self.store().root;
        let path = PathBuf::from(s(a, "path"));
        let full = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        let canon_root = std::fs::canonicalize(&root).map_err(|_| user("error.no_file"))?;
        let canon = std::fs::canonicalize(&full).map_err(|_| user("error.no_file"))?;
        if !canon.starts_with(&canon_root) {
            return Err(user("error.no_file"));
        }
        let bytes = std::fs::read(&canon).map_err(|_| user("error.no_file"))?;
        Ok(crate::data::ingest::decode(&bytes))
    }

    fn import_csv(&self, a: &Value) -> Rpc {
        let source = opt(a, "source")
            .filter(|x| ["phone", "csv"].contains(&x.as_str()))
            .unwrap_or_else(|| "phone".into());
        let text = self.file_text(a)?;
        let raw = csvin::read(&text).map_err(user)?;
        let mut map = csvin::guess(&raw.columns, &csvin::FIELDS);
        if let Some(m) = a["map"].as_object() {
            for (k, v) in m {
                if v.as_str().is_some_and(|x| !x.is_empty()) {
                    map.insert(k.clone(), v.clone());
                } else {
                    map.remove(k);
                }
            }
        }
        if a["peek"].as_bool() == Some(true) {
            return Ok(
                json!({ "columns": raw.columns, "map": map, "rows": raw.rows.len(),
                "fields": csvin::FIELDS.iter().map(|(f, _)| *f).collect::<Vec<_>>(),
                "sample": raw.rows.iter().take(3).collect::<Vec<_>>() }),
            );
        }
        let (tickets, accounts) = csvin::tickets(&raw, &map, &source).map_err(user)?;
        let store = self.store();
        store.upsert_accounts(&accounts).map_err(internal)?;
        let saved = store.upsert(&tickets, now_local()).map_err(internal)?;
        let mut run = store.start_run(&source, true).map_err(internal)?;
        run.status = "done".into();
        run.new_rows = saved.new;
        run.updated_rows = saved.updated;
        run.ended_at = Some(now());
        let _ = store.end_run(&run);
        let _ = template::ensure(&self.data_store(), &self.texts(), &self.lang());
        Ok(json!({ "new": saved.new, "updated": saved.updated, "rows": tickets.len() }))
    }

    fn import_orders(&self, a: &Value) -> Rpc {
        let text = self.file_text(a)?;
        let raw = csvin::read(&text).map_err(user)?;
        let mut map = csvin::guess(&raw.columns, &csvin::ORDER_FIELDS);
        if let Some(m) = a["map"].as_object() {
            for (k, v) in m {
                map.insert(k.clone(), v.clone());
            }
        }
        if a["peek"].as_bool() == Some(true) {
            return Ok(json!({ "columns": raw.columns, "map": map, "rows": raw.rows.len() }));
        }
        let rows = csvin::orders(&raw, &map).map_err(user)?;
        let n = self.store().replace_orders(&rows).map_err(internal)?;
        Ok(json!({ "orders": n }))
    }

    // ---------- template ----------

    fn template_view(&self) -> Value {
        let ds = self.data_store();
        let metrics: Vec<Value> = template::METRICS
            .iter()
            .map(|(id, key, ..)| {
                let m = ds.metric(id);
                json!({ "id": id, "key": key, "name": m.as_ref().map(|m| m.name.clone()), "exists": m.is_some() })
            })
            .collect();
        let store = self.store();
        let counts: Vec<Value> = AI_FIELDS
            .iter()
            .map(|f| {
                let col = if *f == "summary" {
                    "summary <> '{}'"
                } else {
                    "1 = 1"
                };
                let n: i64 = store
                    .conn()
                    .ok()
                    .and_then(|c| {
                        let sql = if *f == "summary" {
                            format!("SELECT count(*) FROM cx_ai WHERE at <> '' AND {col}")
                        } else {
                            format!("SELECT count({f}) FROM cx_ai WHERE at <> ''")
                        };
                        c.query_row(&sql, [], |r| r.get(0)).ok()
                    })
                    .unwrap_or(0);
                json!({ "field": f, "done": n })
            })
            .collect();
        json!({ "object": ds.object(template::OBJECT).is_some(), "metrics": metrics, "ai": counts,
            "types": store.types(), "settings": store.settings(), "tickets": store.ticket_count() })
    }

    fn save_types(&self, a: &Value) -> Rpc {
        let store = self.store();
        let mut t = store.types();
        let old = t.clone();
        for axis in AXES {
            if let Some(list) = a[axis].as_array() {
                let mut out: Vec<String> = vec![];
                for v in list.iter().filter_map(Value::as_str) {
                    let v = clip(v, 40);
                    if !v.is_empty() && !out.contains(&v) {
                        out.push(v);
                    }
                }
                out.truncate(20);
                match axis {
                    "service_type" => t.service_type = out,
                    "customer_type" => t.customer_type = out,
                    _ => t.q_type = out,
                }
            }
        }
        t.suggested = false;
        t.updated_at = now();
        store.put_kv("cx.types", &t).map_err(internal)?;
        store.requeue_types(&old, &t).map_err(internal)?;
        Ok(json!(t))
    }

    fn suggest_types(&self) -> Result<Types, String> {
        let store = self.store();
        let conn = store.conn()?;
        let sample: Vec<String> = {
            let mut st = conn
                .prepare("SELECT body FROM cx_tickets WHERE body <> '' AND inbound = 1 ORDER BY created_at DESC LIMIT 60")
                .map_err(|e| e.to_string())?;
            st.query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .flatten()
                .map(|b| clip(&b, 400))
                .collect()
        };
        if sample.len() < 3 {
            return Err("error.not_enough_tickets".into());
        }
        let v = self
            .model_json(
                &ai::suggest_system(&self.lang()),
                &json!({ "conversations": sample }),
                &ai::suggest_schema(),
            )
            .map_err(|_| "error.model".to_string())?;
        let t = ai::parse_types(&v).ok_or("error.model")?;
        store.put_kv("cx.types", &t)?;
        Ok(t)
    }

    /// AI properties for up to `limit` conversations. Fields a person fixed are kept.
    pub fn classify(&self, limit: usize) -> Result<usize, String> {
        let store = self.store();
        let types = store.types();
        if types.is_empty() {
            return Err("error.no_types".into());
        }
        let ids = store.unclassified(limit.clamp(1, 200));
        let mut done = 0;
        // Failed ones, counted at the end: whether anything else worked says if the model itself was down.
        let mut failed: Vec<(String, String)> = vec![];
        let mut stop = None;
        'all: for chunk in ids.chunks(10) {
            match self.classify_some(&store, &types, chunk) {
                Ok(left) => {
                    done += chunk.len() - left.len();
                    failed.extend(
                        left.into_iter()
                            .map(|id| (id, "error.model_skipped".into())),
                    );
                }
                Err(e) if chunk.len() == 1 => {
                    failed.push((chunk[0].clone(), e.clone()));
                    stop = Some(e);
                }
                // One conversation can fail the whole group: ask for each alone.
                Err(_) => {
                    for id in chunk {
                        match self.classify_some(&store, &types, std::slice::from_ref(id)) {
                            Ok(left) if left.is_empty() => done += 1,
                            Ok(_) => failed.push((id.clone(), "error.model_skipped".into())),
                            Err(e) => {
                                failed.push((id.clone(), e.clone()));
                                stop = Some(e);
                                if done == 0 && failed.len() >= 3 {
                                    break 'all;
                                }
                            }
                        }
                    }
                }
            }
        }
        let ids_failed: Vec<&str> = failed.iter().map(|(id, _)| id.as_str()).collect();
        let works = done > 0 || (!failed.is_empty() && store.ai_known_bad(&ids_failed));
        for (id, e) in &failed {
            store.ai_failed(id, !works, e)?;
        }
        let mut st: AiState = store.kv("cx.ai_state");
        if done > 0 {
            store.ai_recovered()?;
            st = AiState::default();
        } else if works || ids.is_empty() {
            st = AiState::default();
        } else if let Some(e) = stop {
            self.ai_down(&e);
            return Err(e);
        }
        store.put_kv("cx.ai_state", &st)?;
        Ok(done)
    }

    /// Nothing worked: wait 1, 2, 4 ... up to 30 minutes before the next try.
    fn ai_down(&self, e: &str) {
        let store = self.store();
        let mut st: AiState = store.kv("cx.ai_state");
        st.streak = (st.streak + 1).min(6);
        let mins = (1i64 << (st.streak - 1)).min(30);
        st.next_at = Some(crate::cx::util::fmt(
            now_local() + chrono::Duration::minutes(mins),
        ));
        st.error = Some(e.to_string());
        let _ = store.put_kv("cx.ai_state", &st);
    }

    fn clear_ai_state(&self) {
        let _ = self.store().put_kv("cx.ai_state", &AiState::default());
    }

    /// Whether the model should be left alone for now after it failed.
    fn ai_waits(&self, at: chrono::NaiveDateTime) -> bool {
        let st: AiState = self.store().kv("cx.ai_state");
        st.next_at.is_some_and(|n| n > crate::cx::util::fmt(at))
    }

    /// Reads one conversation again because a person asked.
    pub(super) fn classify_one(&self, id: &str) -> Result<(), String> {
        let store = self.store();
        let types = store.types();
        if types.is_empty() {
            return Err("error.no_types".into());
        }
        store.clear_ai_tries(Some(id))?;
        match self.classify_some(&store, &types, &[id.to_string()]) {
            Ok(left) if left.is_empty() => {}
            Ok(_) => return Err("error.model".into()),
            Err(e) => return Err(e),
        }
        self.sync_links();
        Ok(())
    }

    /// One model call. Returns the ids the answer left out.
    fn classify_some(
        &self,
        store: &Store,
        types: &Types,
        chunk: &[String],
    ) -> Result<Vec<String>, String> {
        let mut left: Vec<String> = chunk.to_vec();
        let items: Vec<Value> = chunk
            .iter()
            .filter_map(|id| {
                let body: String = store
                    .conn()
                    .ok()?
                    .query_row("SELECT body FROM cx_tickets WHERE id = ?", [id], |r| {
                        r.get(0)
                    })
                    .ok()?;
                Some(json!({ "id": id, "text": ai::both_ends(&body, 3000) }))
            })
            .collect();
        let v = self
            .model_json(
                &ai::classify_system(&self.lang(), types),
                &json!({ "items": items }),
                &ai::classify_schema(),
            )
            .map_err(|_| "error.model".to_string())?;
        for (id, value) in ai::parse_classified(&v, types) {
            if left.contains(&id) {
                store.save_ai(&id, &value)?;
                left.retain(|x| *x != id);
            }
        }
        store.clear_tried(chunk, &left)?;
        Ok(left)
    }

    fn fix_ai(&self, a: &Value) -> Rpc {
        let id = s(a, "id");
        let field = s(a, "field");
        if !AI_FIELDS.contains(&field.as_str()) {
            return Err(user("error.bad_field"));
        }
        let store = self.store();
        let mut v = store.ai(&id).unwrap_or_default();
        let val = &a["value"];
        let text = val.as_str().map(|x| clip(x, 200)).filter(|x| !x.is_empty());
        match field.as_str() {
            "q_type" => v.q_type = text,
            "service_type" => v.service_type = text,
            "customer_type" => v.customer_type = text,
            "angry" => v.angry = val.as_bool(),
            "sent_in" => v.sent_in = text,
            "sent_out" => v.sent_out = text,
            _ => v.summary = val.clone(),
        }
        if !v.fixed.contains(&field) {
            v.fixed.push(field);
        }
        if v.at.is_empty() {
            v.at = now();
        }
        store.write_ai(&id, &v).map_err(internal)?;
        store.clear_ai_tries(Some(&id)).map_err(internal)?;
        self.sync_links();
        Ok(json!(v))
    }

    // ---------- numbers ----------

    fn kpis(&self, a: &Value) -> Rpc {
        let (r, p) = period_of(a, today());
        let sc = scope_of(a, &r);
        let conn = self.store().conn().map_err(internal)?;
        let cur = metrics::kpis(&conn, &sc).map_err(internal)?;
        let prev = metrics::kpis(&conn, &with_dates(&sc, &p)).map_err(internal)?;
        let qa = self.qa_avg(&conn, &sc)?;
        let qa_prev = self.qa_avg(&conn, &with_dates(&sc, &p))?;
        let tag = cmp_tag(&conn, &r, &p);
        Ok(
            json!({ "range": range_json(&r), "prev": range_json(&p), "cur": cur, "before": prev, "delta": gated(tag, deltas(&cur, &prev)),
            "qa": qa.0, "qa_n": qa.1, "qa_delta": gated(tag, json!(opt_change(qa.0, qa_prev.0))), "period_tag": tag }),
        )
    }

    fn qa_avg(
        &self,
        conn: &rusqlite::Connection,
        sc: &Scope,
    ) -> Result<(Option<f64>, i64), (i64, String)> {
        let (w, p) = sc.sql();
        conn.query_row(
            &format!("SELECT avg(q.total), count(q.total) FROM ({}) b JOIN cx_qa q ON q.ticket = b.id WHERE {w}", metrics::BASE),
            rusqlite::params_from_iter(p),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| internal(e.to_string()))
    }

    fn voc(&self, a: &Value) -> Rpc {
        let (r, p) = period_of(a, today());
        let sc = scope_of(a, &r);
        let axis = opt(a, "axis")
            .filter(|x| AXES.contains(&x.as_str()))
            .unwrap_or_else(|| "q_type".into());
        let sort = opt(a, "sort").unwrap_or_else(|| "surge".into());
        let store = self.store();
        let conn = store.conn().map_err(internal)?;
        let has_orders = store.order_count() > 0;
        let rows = analysis::types(
            &conn,
            &sc,
            &with_dates(&sc, &p),
            &axis,
            &sort,
            has_orders,
            &store.settings(),
        )
        .map_err(internal)?;
        let total = metrics::kpis(&conn, &sc).map_err(internal)?;
        let unclassified: i64 = metrics::kpis_by(&conn, &sc, &axis)
            .map_err(internal)?
            .into_iter()
            .filter(|(v, _)| v.is_empty())
            .map(|(_, k)| k.inbound)
            .sum();
        let s = store.settings();
        let counts: Vec<Value> = AXES
            .iter()
            .map(|ax| json!({ "axis": ax, "n": store.types().of(ax).len() }))
            .collect();
        Ok(
            json!({ "range": range_json(&r), "prev": range_json(&p), "axis": axis, "sort": sort, "rows": rows, "total": total,
            "unclassified": unclassified, "has_orders": has_orders, "labor_cost": s.labor_cost, "work_minutes": s.work_minutes,
            "days": analysis::trend_days(&sc.from, &sc.to), "marks": store.marks(&axis), "axes": counts,
            "products": self.products(&conn) }),
        )
    }

    fn products(&self, conn: &rusqlite::Connection) -> Vec<String> {
        conn.prepare("SELECT DISTINCT product FROM cx_tickets WHERE product <> '' ORDER BY product LIMIT 100")
            .and_then(|mut st| st.query_map([], |r| r.get::<_, String>(0)).map(|r| r.flatten().collect()))
            .unwrap_or_default()
    }

    fn tickets(&self, a: &Value) -> Rpc {
        let (r, _) = period_of(a, today());
        let sc = scope_of(a, &r);
        let conn = self.store().conn().map_err(internal)?;
        let (total, rows) = analysis::ticket_rows(
            &conn,
            &sc,
            &s(a, "sort"),
            a["limit"].as_i64().unwrap_or(20).clamp(1, 200),
            a["offset"].as_i64().unwrap_or(0).max(0),
        )
        .map_err(internal)?;
        Ok(json!({ "total": total, "rows": rows }))
    }

    fn ticket(&self, id: &str) -> Rpc {
        let store = self.store();
        let conn = store.conn().map_err(internal)?;
        let t = conn
            .query_row(
                &format!("SELECT b.id, b.source, b.ext_id, b.channel, b.status, b.created_at, b.first_response_at, b.close_eff, b.customer_name, \
b.frt_min, b.handle_min, b.resolve_min, b.csat, b.subject, b.start_agent, b.end_agent, b.tags, b.sla_met, b.recontact FROM ({}) b WHERE b.id = ?", metrics::BASE),
                [id],
                |r| {
                    Ok(json!({ "id": r.get::<_, String>(0)?, "source": r.get::<_, String>(1)?, "ext_id": r.get::<_, String>(2)?,
                        "channel": r.get::<_, String>(3)?, "status": r.get::<_, String>(4)?, "at": r.get::<_, String>(5)?,
                        "first_response_at": r.get::<_, Option<String>>(6)?, "closed_at": r.get::<_, Option<String>>(7)?,
                        "customer": r.get::<_, Option<String>>(8)?, "frt": r.get::<_, Option<f64>>(9)?, "handle": r.get::<_, Option<f64>>(10)?,
                        "resolve": r.get::<_, Option<f64>>(11)?, "csat": r.get::<_, Option<f64>>(12)?, "subject": r.get::<_, String>(13)?,
                        "start_agent": r.get::<_, String>(14)?, "end_agent": r.get::<_, String>(15)?,
                        "tags": serde_json::from_str::<Value>(&r.get::<_, String>(16)?).unwrap_or(json!([])),
                        "sla_met": r.get::<_, Option<i64>>(17)?.map(|v| v == 1), "recontact": r.get::<_, i64>(18)? == 1 }))
                },
            )
            .map_err(|_| user("error.not_found"))?;
        let accounts = store.accounts();
        let people = store.people();
        let name_of = |acc: &str| -> String {
            accounts
                .iter()
                .find(|x| x.id == acc)
                .and_then(|x| {
                    people
                        .iter()
                        .find(|p| p.id == x.person)
                        .map(|p| p.name.clone())
                        .or(Some(x.name.clone()))
                })
                .unwrap_or_default()
        };
        let messages: Vec<Value> = store
            .messages(id)
            .into_iter()
            .map(|(n, m)| json!({ "seq": n, "at": m.at, "sender": m.sender, "name": if m.sender == "agent" { name_of(&m.account) } else { String::new() }, "text": m.text }))
            .collect();
        let qa = store.qa(id).map(|(version, total, items, at)| json!({ "version": version, "total": total, "items": items, "at": at }));
        let agent_qa = self.agent_qa_avg(&conn, t["end_agent"].as_str().unwrap_or_default());
        Ok(
            json!({ "ticket": t, "start_name": name_of(t["start_agent"].as_str().unwrap_or_default()),
            "end_name": name_of(t["end_agent"].as_str().unwrap_or_default()), "messages": messages,
            "ai": store.ai(id), "qa": qa, "edits": store.qa_edits(id), "agent_qa": agent_qa }),
        )
    }

    fn agent_qa_avg(&self, conn: &rusqlite::Connection, account: &str) -> Option<f64> {
        conn.query_row(
            "SELECT avg(q.total) FROM cx_qa q JOIN cx_tickets t ON t.id = q.ticket JOIN cx_accounts a ON a.id = t.agent_account \
WHERE a.person = (SELECT person FROM cx_accounts WHERE id = ?) AND a.person <> ''",
            [account],
            |r| r.get(0),
        )
        .ok()
        .flatten()
    }

    fn keywords(&self, a: &Value) -> Rpc {
        let (r, p) = period_of(a, today());
        let sc = scope_of(a, &r);
        let store = self.store();
        let s = store.settings();
        let conn = store.conn().map_err(internal)?;
        // Two periods the person picked, or the screen's period against the one before.
        let (ra, rb) = match (
            period::parse(&s_or(a, "a_from")),
            period::parse(&s_or(a, "a_to")),
            period::parse(&s_or(a, "b_from")),
            period::parse(&s_or(a, "b_to")),
        ) {
            (Some(af), Some(at), Some(bf), Some(bt)) => (
                Range {
                    from: af.min(at),
                    to: af.max(at),
                    monthly: false,
                },
                Range {
                    from: bf.min(bt),
                    to: bf.max(bt),
                    monthly: false,
                },
            ),
            _ => (r, p),
        };
        let risk = self.risk_words(&s);
        let rows = analysis::keywords(
            &conn,
            &with_dates(&sc, &ra),
            &with_dates(&sc, &rb),
            &s,
            &risk,
            50,
        )
        .map_err(internal)?;
        let spikes: Vec<_> = rows.iter().filter(|k| k.spike).cloned().collect();
        Ok(
            json!({ "range": range_json(&ra), "prev": range_json(&rb), "rows": rows, "spikes": spikes,
            "spike_pct": s.spike_pct, "spike_min": s.spike_min, "risk_words": risk }),
        )
    }

    /// Words counted in the customers' own messages: the person's list, else the one in the texts.
    fn risk_words(&self, s: &Settings) -> Vec<String> {
        s.risk_words.clone().unwrap_or_else(|| {
            self.t("risk.words", &[])
                .split(',')
                .map(|w| w.trim().to_string())
                .filter(|w| !w.is_empty())
                .collect()
        })
    }

    fn agents(&self, a: &Value) -> Rpc {
        let (r, p) = period_of(a, today());
        let sc = scope_of(a, &r);
        let store = self.store();
        let s = store.settings();
        let conn = store.conn().map_err(internal)?;
        let people = store.people();
        let rows =
            analysis::agents(&conn, &sc, &with_dates(&sc, &p), &s, &people).map_err(internal)?;
        let mut all = sc.clone();
        all.person = None;
        let cur = metrics::kpis(&conn, &all).map_err(internal)?;
        let prev = metrics::kpis(&conn, &with_dates(&all, &p)).map_err(internal)?;
        let qa = self.qa_avg(&conn, &all)?;
        let qa_prev = self.qa_avg(&conn, &with_dates(&all, &p))?;
        let mut chan = all.clone();
        chan.channel = None;
        let by = metrics::kpis_by(&conn, &chan, "channel").map_err(internal)?;
        let shares = metrics::shares(&by);
        let channels: Vec<Value> = by
            .iter()
            .map(|(c, k)| json!({ "channel": c, "share": shares.get(c), "kpis": k }))
            .collect();
        let versions: i64 = rows.iter().map(|r| r.qa_versions).max().unwrap_or(0);
        let tag = cmp_tag(&conn, &r, &p);
        Ok(
            json!({ "range": range_json(&r), "prev": range_json(&p), "rows": rows, "cur": cur, "before": prev,
            "delta": gated(tag, deltas(&cur, &prev)), "qa": qa.0, "qa_n": qa.1, "qa_delta": gated(tag, json!(opt_change(qa.0, qa_prev.0))), "period_tag": tag,
            "channels": channels, "settings": s, "criteria_changed": versions > 1 }),
        )
    }

    fn staffing(&self, a: &Value) -> Rpc {
        let grain = opt(a, "grain")
            .filter(|g| ["week", "month", "quarter"].contains(&g.as_str()))
            .unwrap_or_else(|| "week".into());
        let store = self.store();
        let s = store.settings();
        let conn = store.conn().map_err(internal)?;
        let mut list = vec![];
        for (from, to) in analysis::staffing_periods(&grain, today()) {
            let sc = Scope::period(&from, &to);
            let (st, by) = analysis::staffing_for(&conn, &sc, &s).map_err(internal)?;
            let channels: Vec<Value> = by
                .iter()
                .map(|(c, k)| json!({ "channel": c, "inbound": k.inbound, "handle_total": k.handle_total, "concurrency": s.concurrency_of(c), "load": k.handle_total / s.concurrency_of(c) }))
                .collect();
            list.push(json!({ "from": from, "to": to, "staffing": st, "channels": channels, "inbound": by.iter().map(|(_, k)| k.inbound).sum::<i64>() }));
        }
        Ok(
            json!({ "grain": grain, "periods": list, "settings": s, "target": metrics::TARGET_OCCUPANCY * 100.0,
            "bands": metrics::BANDS.iter().map(|(lo, k, tone)| json!({ "from": if lo.is_finite() { json!(lo) } else { Value::Null }, "key": k, "tone": tone })).collect::<Vec<_>>() }),
        )
    }

    // ---------- quality ----------

    fn qa_view(&self) -> Value {
        let store = self.store();
        let c = store.qa_criteria();
        let (done, _) = store.qa_counts(c.version);
        let pending = if c.items.is_empty() {
            0
        } else {
            store.qa_pending(c.version, &c.target, 100_000).len()
        };
        json!({ "criteria": c, "done": done, "pending": pending })
    }

    fn save_qa(&self, a: &Value) -> Rpc {
        let store = self.store();
        let old = store.qa_criteria();
        let mut c: QaCriteria = serde_json::from_value(a["criteria"].clone())
            .map_err(|_| user("error.bad_criteria"))?;
        c.items.retain(|x| !x.name.trim().is_empty());
        for x in c.items.iter_mut() {
            x.name = clip(&x.name, 40);
            x.rule = clip(&x.rule, 300);
            x.good = clip(&x.good, 300);
            x.bad = clip(&x.bad, 300);
            x.bands = clip(&x.bands, 300);
            x.weight = if x.weight.is_finite() {
                x.weight.clamp(0.0, 100.0).round()
            } else {
                0.0
            };
            if x.id.is_empty() {
                x.id = new_id();
            }
        }
        if c.items.is_empty() {
            return Err(user("error.need_criteria"));
        }
        c.forbidden = c
            .forbidden
            .iter()
            .map(|f| clip(f, 60))
            .filter(|f| !f.is_empty())
            .collect();
        c.forbidden.dedup();
        c.penalty = c.penalty.abs().min(100.0);
        if !["all", "angry"].contains(&c.target.as_str()) && !CHANNELS.contains(&c.target.as_str())
        {
            c.target = "all".into();
        }
        if !["closed", "manual"].contains(&c.start.as_str()) {
            c.start = "closed".into();
        }
        let changed = c.items != old.items
            || c.forbidden != old.forbidden
            || c.penalty != old.penalty
            || c.context != old.context;
        c.history = old.history.clone();
        c.version = old.version;
        if changed {
            if old.version > 0 {
                c.history
                    .push(json!({ "version": old.version, "saved_at": old.saved_at }));
            }
            c.version = old.version + 1;
        }
        c.saved_at = now();
        store.put_kv("cx.qa", &c).map_err(internal)?;
        Ok(self.qa_view())
    }

    /// Checks one conversation (`id`) or the next ones waiting. Scores a person changed are kept.
    fn run_qa(&self, a: &Value) -> Rpc {
        let store = self.store();
        let c = store.qa_criteria();
        if c.items.is_empty() {
            return Err(user("error.need_criteria"));
        }
        let ids = match opt(a, "id") {
            Some(id) => vec![id],
            None => store.qa_pending(
                c.version,
                &c.target,
                a["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize,
            ),
        };
        let mut done = 0;
        for id in ids {
            self.check_one(&store, &c, &id).map_err(internal)?;
            done += 1;
        }
        Ok(json!({ "done": done }))
    }

    pub fn check_one(&self, store: &Store, c: &QaCriteria, id: &str) -> Result<(), String> {
        let msgs = store.messages(id);
        if msgs.is_empty() {
            return Err("error.no_messages".into());
        }
        let v = self
            .model_json(
                &ai::qa_system(c, &self.lang()),
                &json!({ "conversation": ai::transcript(&msgs) }),
                &ai::qa_schema(),
            )
            .map_err(|_| "error.model".to_string())?;
        let (mut items, forbidden) = ai::parse_qa(&v, &c.items, msgs.len());
        items.push(ai::forbidden_item(&forbidden, c.penalty));
        if let Some((_, _, old, _)) = store.qa(id) {
            ai::keep_edits(&mut items, &old);
        }
        let total = ai::qa_total(&items);
        store.put_qa(id, c.version, Some(total), &items, None)
    }

    fn edit_qa(&self, a: &Value) -> Rpc {
        let id = s(a, "id");
        let criterion = s(a, "criterion");
        let reason = clip(&s(a, "reason"), 300);
        if reason.is_empty() {
            return Err(user("error.need_reason"));
        }
        let score = a["score"]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or(user("error.bad_score"))?;
        let store = self.store();
        let (version, _, mut items, _) = store.qa(&id).ok_or(user("error.not_found"))?;
        let item = items
            .iter_mut()
            .find(|i| i.criterion == criterion)
            .ok_or(user("error.not_found"))?;
        let score = if item.criterion == "forbidden" {
            score.clamp(-100.0, 0.0)
        } else {
            score.clamp(0.0, item.max)
        };
        let before = item.score;
        if item.model_score.is_none() {
            item.model_score = Some(before);
        }
        item.score = score;
        item.edited = true;
        item.reason = reason.clone();
        let total = ai::qa_total(&items);
        store
            .put_qa(&id, version, Some(total), &items, None)
            .map_err(internal)?;
        store
            .add_qa_edit(&id, &criterion, Some(before), score, &reason)
            .map_err(internal)?;
        Ok(json!({ "total": total, "items": items, "edits": store.qa_edits(&id) }))
    }

    // ---------- overview questions ----------

    fn summary(&self, a: &Value) -> Rpc {
        let (r, p) = period_of(a, today());
        let sc = scope_of(a, &r);
        let prev = with_dates(&sc, &p);
        let store = self.store();
        let s = store.settings();
        let conn = store.conn().map_err(internal)?;
        let cur = metrics::kpis(&conn, &sc).map_err(internal)?;
        let before = metrics::kpis(&conn, &prev).map_err(internal)?;
        let by_channel = metrics::kpis_by(&conn, &sc, "channel").map_err(internal)?;
        let has_orders = store.order_count() > 0;
        let rows = analysis::types(
            &conn,
            &sc,
            &prev,
            "q_type",
            "tickets",
            has_orders,
            &store.settings(),
        )
        .map_err(internal)?;
        let pick = |mut list: Vec<analysis::TypeRow>, sort: &str| {
            analysis::sort_types(&mut list, sort);
            list.into_iter().take(3).collect::<Vec<_>>()
        };
        let categories = pick(rows.clone(), "tickets");
        let long = pick(rows.clone(), "handle");
        let ltv = if has_orders {
            Some(pick(rows.clone(), "ltv"))
        } else {
            None
        };
        let people = store.people();
        let agents = analysis::agents(&conn, &sc, &prev, &s, &people).map_err(internal)?;
        let qa_low: Vec<&analysis::AgentRow> = agents
            .iter()
            .filter(|x| x.qa_n >= s.qa_min_checks && x.qa.is_some_and(|q| q < s.qa_low))
            .collect();
        // Staffing reads the last week that has ended, whatever the screen's period is.
        let (wf, wt) = analysis::last_full_week(today());
        let mut week = sc.clone();
        week.from = wf;
        week.to = wt;
        let (st, _) = analysis::staffing_for(&conn, &week, &s).map_err(internal)?;
        let mut actions: Vec<Value> = vec![];
        let mut surging: Vec<&analysis::TypeRow> = rows
            .iter()
            .filter(|x| analysis::is_spike(x.cur.inbound, x.prev.inbound, &s))
            .collect();
        surging.sort_by(|a, b| {
            b.delta
                .unwrap_or(f64::MAX)
                .partial_cmp(&a.delta.unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if let Some(x) = surging.first() {
            actions.push(
                json!({ "kind": "surge", "value": x.value, "delta": x.delta, "n": x.cur.inbound }),
            );
        }
        if let Some(o) = st.occupancy.filter(|_| st.partial.is_empty()) {
            if o >= 95.0 {
                actions.push(json!({ "kind": "hire", "occupancy": o, "gap": st.gap }));
            } else if o < 50.0 && st.agents > 1 {
                actions.push(json!({ "kind": "cut", "occupancy": o, "gap": st.gap }));
            }
        }
        if let Some(x) = ltv
            .as_ref()
            .and_then(|l| l.first())
            .filter(|x| x.ltv.as_ref().is_some_and(|l| l.loss > 0.0))
        {
            actions.push(
                json!({ "kind": "ltv", "value": x.value, "loss": x.ltv.as_ref().map(|l| l.loss) }),
            );
        }
        if let Some(x) = long
            .first()
            .filter(|x| x.cur.handle_total > 0.0 && cur.handle_missing == 0)
        {
            actions.push(
                json!({ "kind": "long", "value": x.value, "hours": x.cur.handle_total / 60.0 }),
            );
        }
        if !qa_low.is_empty() {
            actions.push(json!({ "kind": "qa_low", "n": qa_low.len() }));
        }
        actions.truncate(3);
        let top = agents
            .first()
            .map(|x| json!({ "name": x.name, "n": x.cur.inbound + x.cur.outbound }));
        let bottom = agents
            .last()
            .filter(|_| agents.len() > 1)
            .map(|x| json!({ "name": x.name, "n": x.cur.inbound + x.cur.outbound }));
        Ok(json!({
            "range": range_json(&r), "prev": range_json(&p), "tickets": store.ticket_count(),
            "inbound": { "cur": cur, "before": before, "delta": gated(cmp_tag(&conn, &r, &p), deltas(&cur, &before)), "channels": by_channel.iter().map(|(c, k)| json!({ "channel": c, "n": k.inbound })).collect::<Vec<_>>() },
            "categories": categories, "long": long, "ltv": ltv, "has_orders": has_orders,
            "agents": { "n": agents.len(), "top": top, "bottom": bottom, "qa_low": qa_low.len() },
            "staffing": st, "staffing_range": { "from": week.from, "to": week.to }, "period_tag": cmp_tag(&conn, &r, &p), "actions": actions, "labor_cost": s.labor_cost, "work_minutes": s.work_minutes,
        }))
    }

    // ---------- export ----------

    /// Conversation list as CSV in `<data>/exports`. Customer name, email and phone are masked unless `contacts`.
    fn export(&self, a: &Value) -> Rpc {
        let (r, _) = period_of(a, today());
        let sc = scope_of(a, &r);
        let contacts = a["contacts"].as_bool().unwrap_or(false);
        let store = self.store();
        let conn = store.conn().map_err(internal)?;
        let (w, p) = sc.sql();
        let sql = format!(
            "SELECT b.id, b.created_at, b.channel, coalesce(pp.name, ''), coalesce(b.customer_name, ''), coalesce(b.customer_email, ''), \
coalesce(b.customer_phone, ''), coalesce(b.q_type, ''), coalesce(b.service_type, ''), coalesce(b.customer_type, ''), b.angry, \
coalesce(b.sent_in, ''), b.frt_min, b.handle_min, b.resolve_min, b.csat, q.total, \
coalesce((SELECT json_extract(a.summary, '$.ask') FROM cx_ai a WHERE a.ticket = b.id), b.subject) \
FROM ({}) b LEFT JOIN cx_qa q ON q.ticket = b.id LEFT JOIN cx_people pp ON pp.id = b.person WHERE {w} ORDER BY b.created_at DESC LIMIT 100000",
            metrics::BASE
        );
        let num = |v: Option<f64>| v.map(|x| format!("{:.1}", x)).unwrap_or_default();
        let mut lines = vec![
            [
                "id",
                "created_at",
                "channel",
                "agent",
                "customer",
                "email",
                "phone",
                "q_type",
                "service_type",
                "customer_type",
                "angry",
                "sentiment",
                "first_response_min",
                "handle_min",
                "resolve_min",
                "csat",
                "qa",
                "summary",
            ]
            .iter()
            .map(|k| csv_cell(&self.t(&format!("export.{k}"), &[])))
            .collect::<Vec<_>>()
            .join(","),
        ];
        let mut st = conn.prepare(&sql).map_err(|e| internal(e.to_string()))?;
        let rows = st
            .query_map(rusqlite::params_from_iter(p), |r| {
                let name: String = r.get(4)?;
                let email: String = r.get(5)?;
                let phone: String = r.get(6)?;
                let cells = [
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    if contacts { name } else { mask_name(&name) },
                    if contacts { email } else { mask_email(&email) },
                    if contacts { phone } else { mask_phone(&phone) },
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?.to_string(),
                    r.get::<_, String>(11)?,
                    num(r.get(12)?),
                    num(r.get(13)?),
                    num(r.get(14)?),
                    num(r.get(15)?),
                    num(r.get(16)?),
                    r.get::<_, Option<String>>(17)?.unwrap_or_default(),
                ];
                Ok(cells
                    .iter()
                    .map(|c| csv_cell(c))
                    .collect::<Vec<_>>()
                    .join(","))
            })
            .map_err(|e| internal(e.to_string()))?;
        let mut n = 0;
        for row in rows.flatten() {
            lines.push(row);
            n += 1;
        }
        let name = format!(
            "{} {}-{}",
            self.t("export.name", &[]),
            r.start_ymd(),
            r.end_ymd()
        );
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        let path = self
            .env()
            .data
            .join("exports")
            .join(format!("cx-{}-{stamp}.csv", r.end_ymd()));
        let id = new_id();
        let bstore = crate::board::store::Store::new(&self.env().data, &self.env().db);
        bstore
            .export_start(&id, &clip(&name, 80), "csv")
            .map_err(internal)?;
        let text = format!("\u{feff}{}\n", lines.join("\n"));
        match write_atomic(&path, text.as_bytes()) {
            Ok(()) => bstore.export_finish(&id, Ok(&path)),
            Err(e) => {
                bstore.export_finish(&id, Err(&e));
                return Err(user("error.write"));
            }
        }
        Ok(json!({ "path": path.to_string_lossy(), "rows": n, "masked": !contacts }))
    }

    // ---------- alerts and reports ----------

    /// Facts for the alert kinds that watch conversations.
    fn alert_facts(&self, a: &Value) -> Rpc {
        let store = self.store();
        let conn = store.conn().map_err(internal)?;
        match s(a, "kind").as_str() {
            "angry" => {
                let since = s(a, "since");
                // Reading an old conversation again (new types, a second try) is not news.
                let fresh = crate::cx::util::parse(&since)
                    .map(|t| crate::cx::util::fmt(t - chrono::Duration::hours(24)))
                    .unwrap_or_default();
                let mut st = conn
                    .prepare(
                        "SELECT t.id, t.channel, t.created_at, coalesce(json_extract(a.summary, '$.ask'), t.subject), a.at FROM cx_ai a \
JOIN cx_tickets t ON t.id = a.ticket WHERE a.angry = 1 AND a.at > ?1 AND t.inbound = 1 \
AND coalesce(t.last_message_at, t.updated_at) >= ?2 ORDER BY a.at LIMIT 50",
                    )
                    .map_err(|e| internal(e.to_string()))?;
                let list: Vec<Value> = st
                    .query_map([&since, &fresh], |r| {
                        Ok(json!({ "id": r.get::<_, String>(0)?, "channel": r.get::<_, String>(1)?, "at": r.get::<_, String>(2)?,
                            "summary": r.get::<_, Option<String>>(3)?.unwrap_or_default(), "seen": r.get::<_, String>(4)? }))
                    })
                    .map_err(|e| internal(e.to_string()))?
                    .flatten()
                    .collect();
                Ok(json!({ "tickets": list }))
            }
            "keywords" => {
                let (from, to, pf, pt) =
                    (s(a, "from"), s(a, "to"), s(a, "prev_from"), s(a, "prev_to"));
                let mut s2 = store.settings();
                if let Some(v) = a["spike_pct"].as_f64() {
                    s2.spike_pct = v;
                }
                if let Some(v) = a["spike_min"].as_i64() {
                    s2.spike_min = v.max(1);
                }
                let want = opt(a, "keyword");
                let mut risk = self.risk_words(&s2);
                // The word a rule watches is counted in the messages too, whatever the model picked.
                if let Some(w) = want.as_ref().filter(|w| !risk.contains(w)) {
                    risk.push(w.clone());
                }
                let rows = analysis::keywords(
                    &conn,
                    &Scope::period(&from, &to),
                    &Scope::period(&pf, &pt),
                    &s2,
                    &risk,
                    200,
                )
                .map_err(internal)?;
                let rows: Vec<_> = rows
                    .into_iter()
                    .filter(|k| want.as_ref().is_none_or(|w| k.keyword.contains(w.as_str())))
                    .collect();
                Ok(json!({ "rows": rows }))
            }
            _ => Err(user("error.bad_kind")),
        }
    }

    /// Report lines for the parts a report rule includes, over `from`..`to` against the period before.
    fn report_lines(&self, a: &Value) -> Rpc {
        let from = s(a, "from");
        let to = s(a, "to");
        let (Some(f), Some(t)) = (period::parse(&from), period::parse(&to)) else {
            return Err(user("error.bad_period"));
        };
        let r = Range {
            from: f,
            to: t,
            monthly: a["monthly"].as_bool().unwrap_or(false),
        };
        let p = r.previous();
        let sc = Scope::period(&from, &to);
        let prev = with_dates(&sc, &p);
        let lang = opt(a, "lang").unwrap_or_else(|| self.lang());
        let texts = self.texts();
        let tt = |k: &str, v: &[(&str, String)]| texts.t(&lang, &format!("report.{k}"), v);
        let store = self.store();
        let s = store.settings();
        let conn = store.conn().map_err(internal)?;
        let fmt_n = |v: f64| crate::util::format_value(v, "", &lang);
        let pct = |v: Option<f64>| v.map(crate::util::signed_pct).unwrap_or_else(|| "-".into());
        let has_orders = store.order_count() > 0;
        let rows = analysis::types(
            &conn,
            &sc,
            &prev,
            "q_type",
            "tickets",
            has_orders,
            &store.settings(),
        )
        .map_err(internal)?;
        let mut out = vec![];
        for part in a["include"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            match part {
                "voc_top" => {
                    for x in rows.iter().take(3) {
                        out.push(tt(
                            "voc_top",
                            &[
                                ("type", x.value.clone()),
                                ("n", fmt_n(x.cur.inbound as f64)),
                                ("delta", pct(x.delta)),
                            ],
                        ));
                    }
                }
                "keywords" => {
                    let k = analysis::keywords(&conn, &sc, &prev, &s, &self.risk_words(&s), 100)
                        .map_err(internal)?;
                    let spikes: Vec<String> = k
                        .iter()
                        .filter(|x| x.spike)
                        .take(3)
                        .map(|x| match x.delta {
                            Some(d) => format!("{} {}", x.keyword, crate::util::signed_pct(d)),
                            None => format!("{} {}", x.keyword, tt("new", &[])),
                        })
                        .collect();
                    if !spikes.is_empty() {
                        out.push(tt("keywords", &[("list", spikes.join(", "))]));
                    }
                }
                "ltv" if has_orders => {
                    let mut l = rows.clone();
                    analysis::sort_types(&mut l, "ltv");
                    for x in l
                        .iter()
                        .take(3)
                        .filter(|x| x.ltv.as_ref().is_some_and(|l| l.loss > 0.0))
                    {
                        out.push(tt(
                            "ltv",
                            &[
                                ("type", x.value.clone()),
                                (
                                    "amount",
                                    fmt_n(x.ltv.as_ref().map(|l| l.loss).unwrap_or(0.0)),
                                ),
                            ],
                        ));
                    }
                }
                "staffing" => {
                    let (st, _) = analysis::staffing_for(&conn, &sc, &s).map_err(internal)?;
                    if let Some(o) = st.occupancy {
                        out.push(tt(
                            "staffing",
                            &[
                                ("pct", format!("{:.0}%", o)),
                                ("band", texts.t(&lang, &format!("band.{}", st.band), &[])),
                                ("needed", st.needed.unwrap_or(0).to_string()),
                                ("agents", st.agents.to_string()),
                            ],
                        ));
                    }
                }
                "long_voc" => {
                    let mut l = rows.clone();
                    analysis::sort_types(&mut l, "handle");
                    for x in l.iter().take(3).filter(|x| x.cur.handle_total > 0.0) {
                        out.push(tt(
                            "long_voc",
                            &[
                                ("type", x.value.clone()),
                                ("hours", format!("{:.1}", x.cur.handle_total / 60.0)),
                            ],
                        ));
                    }
                }
                "agents" => {
                    let ag = analysis::agents(&conn, &sc, &prev, &s, &store.people())
                        .map_err(internal)?;
                    if let (Some(top), Some(low)) = (ag.first(), ag.last()) {
                        out.push(tt(
                            "agents",
                            &[
                                ("n", ag.len().to_string()),
                                ("top", top.name.clone()),
                                ("top_n", (top.cur.inbound + top.cur.outbound).to_string()),
                                ("low", low.name.clone()),
                                ("low_n", (low.cur.inbound + low.cur.outbound).to_string()),
                            ],
                        ));
                    }
                }
                "quotes" => {
                    for x in rows.iter().take(3) {
                        let mut q = sc.clone();
                        q.types = vec![("q_type".into(), x.value.clone())];
                        if let Some(line) = analysis::quotes(&conn, &q, 1)
                            .map_err(internal)?
                            .into_iter()
                            .next()
                        {
                            out.push(tt("quote", &[("type", x.value.clone()), ("text", line)]));
                        }
                    }
                }
                "qa_fail" => {
                    let n: i64 = conn
                        .query_row(
                            &format!("SELECT count(*) FROM ({}) b JOIN cx_qa q ON q.ticket = b.id WHERE b.day >= ? AND b.day <= ? AND q.total < ?", metrics::BASE),
                            rusqlite::params![from, to, s.qa_low],
                            |r| r.get(0),
                        )
                        .map_err(|e| internal(e.to_string()))?;
                    out.push(tt(
                        "qa_fail",
                        &[("n", n.to_string()), ("limit", format!("{:.0}", s.qa_low))],
                    ));
                }
                _ => {}
            }
        }
        Ok(json!({ "lines": out, "range": range_json(&r) }))
    }

    // ---------- background ----------

    fn tick(self: &Arc<Self>) {
        let store = self.store();
        let at = now_local();
        for kind in CONNECTORS {
            let c = store.connector(kind);
            if connect::due(&c, at) && !lock(&self.syncing).contains(kind) {
                let _ = self.start_sync(kind, false);
            }
        }
        if self.working.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = self.clone();
        let work = move || {
            let store = app.store();
            let due = {
                let mut last = lock(&app.last_rederive);
                let d = last.is_none_or(|l| (at - l).num_minutes() >= 10);
                if d {
                    *last = Some(at);
                }
                d
            };
            if due {
                let _ = store.rederive(at, true);
                let _ = template::ensure(&app.data_store(), &app.texts(), &app.lang());
            }
            // New conversations are on the list before the model is asked: it may be slow or failing.
            app.sync_links();
            if !app.ai_waits(at) {
                if store.types().is_empty()
                    && store.ticket_count() >= 20
                    && let Err(e) = app.suggest_types()
                {
                    app.ai_down(&e);
                }
                if !store.types().is_empty() {
                    let _ = app.classify(30);
                }
            }
            app.sync_tasks();
            let c = store.qa_criteria();
            if !c.items.is_empty() && c.start == "closed" {
                for id in store.qa_pending(c.version, &c.target, 10) {
                    if app.check_one(&store, &c, &id).is_err() {
                        break;
                    }
                }
            }
            app.working.store(false, Ordering::SeqCst);
        };
        if cfg!(test) {
            work();
        } else {
            thread::spawn(work);
        }
    }
}

fn s_or(a: &Value, k: &str) -> String {
    s(a, k)
}
