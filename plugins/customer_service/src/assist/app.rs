use crate::assist::engine::{self, MetricFacts, W, Win};
use crate::assist::model::*;
use crate::assist::store::Store;
use crate::link::Link;
use crate::rpc::{NOT_FOUND, Rpc, lock, opt, s, user};
use crate::text::Texts;
use crate::util::{format_value, new_id, now};
use chrono::{DateTime, Duration as CDuration, Local, Utc};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

pub const METHODS: [&str; 20] = [
    "overview",
    "recommend",
    "ideas",
    "rec",
    "recs",
    "latest",
    "update_option",
    "make_task",
    "delete_rec",
    "set_scope",
    "decisions",
    "decision",
    "save_decision",
    "delete_decision",
    "object_fields",
    "judgments",
    "scan",
    "judge",
    "add_choice",
    "format_value",
];
/// Records a repeat decision looks at each time: the newest ones.
const SCAN_RECORDS: usize = 30;
const JUDGE_BATCH: usize = 10;
const SCAN_EVERY_MIN: i64 = 10;

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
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
    ticking: AtomicBool,
    scanning: Mutex<HashSet<String>>,
}

impl App {
    pub fn new(host: Link) -> Self {
        App {
            host,
            env: RwLock::new(Env::default()),
            texts: RwLock::new(Texts::default()),
            ticking: AtomicBool::new(false),
            scanning: Mutex::new(HashSet::new()),
        }
    }

    fn env(&self) -> Env {
        self.env.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn store(&self) -> Store {
        Store::new(&self.env().db)
    }

    fn lang(&self) -> String {
        self.env().lang
    }

    fn model(&self) -> String {
        self.env().config["model"]
            .as_str()
            .unwrap_or("auto")
            .to_string()
    }

    fn texts(&self) -> Texts {
        self.texts.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn dl(&self, method: &str, args: Value) -> Result<Value, String> {
        self.host.call("data", method, args)
    }

    pub fn handle(self: &Arc<Self>, method: &str, p: &Value) -> Rpc {
        match method {
            "activate" => self.activate(&p["host"]),
            "call" => self.call(p["method"].as_str().unwrap_or_default(), &p["args"]),
            "tick" => {
                let at = p["now"]
                    .as_str()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(Utc::now);
                self.tick(at);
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
                    .map(String::from)
                    .or_else(|| std::env::var("TTING_TASK_MANAGER_PLUGIN_DATA").ok())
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
        *self.texts.write().unwrap_or_else(|e| e.into_inner()) = Texts::load(&env.dir, "assist");
        // A run cut off by a restart would stay `running` forever.
        let store = self.store();
        for mut r in store.recs_with_status("running") {
            r.status = "error".into();
            r.error = Some("error.interrupted".into());
            let _ = store.put_rec(&r);
        }
        Ok(Value::Null)
    }

    pub fn call(self: &Arc<Self>, method: &str, a: &Value) -> Rpc {
        let id = s(a, "id");
        match method {
            "overview" => Ok(self.overview()),
            "recommend" => self.start(a, "recommend"),
            "ideas" => self.start(a, "ideas"),
            "rec" => self
                .store()
                .rec(&id)
                .map(|r| json!(r))
                .ok_or(user("error.not_found")),
            "recs" => {
                let kind = opt(a, "kind").filter(|k| k == "recommend" || k == "ideas");
                let limit = a["limit"].as_u64().unwrap_or(100).clamp(1, 500) as usize;
                Ok(json!({ "recs": self.store().recs(kind.as_deref(), limit) }))
            }
            "latest" => {
                let kind = opt(a, "kind").unwrap_or_else(|| "recommend".into());
                Ok(self
                    .store()
                    .latest(&kind, &s(a, "alert"), &s(a, "metric"))
                    .map(|r| json!(r))
                    .unwrap_or(Value::Null))
            }
            "update_option" => self.update_option(a),
            "make_task" => self.make_task(a),
            "delete_rec" => {
                if !self.store().delete_rec(&id).map_err(|e| (-32603, e))? {
                    return Err(user("error.not_found"));
                }
                Ok(Value::Null)
            }
            "set_scope" => {
                let scope: Scope = serde_json::from_value(a["scope"].clone())
                    .map_err(|_| user("error.bad_scope"))?;
                self.store()
                    .kv_put("scope", &json!(scope))
                    .map_err(|e| (-32603, e))?;
                Ok(json!(scope))
            }
            "decisions" => Ok(json!({ "decisions": self.store().decisions() })),
            "decision" => self
                .store()
                .decision(&id)
                .map(|d| json!(d))
                .ok_or(user("error.not_found")),
            "save_decision" => self.save_decision(if a["decision"].is_object() {
                &a["decision"]
            } else {
                a
            }),
            "delete_decision" => {
                if !self.store().delete_decision(&id).map_err(|e| (-32603, e))? {
                    return Err(user("error.not_found"));
                }
                Ok(Value::Null)
            }
            "object_fields" => self.object_fields(&s(a, "object")),
            "judgments" => self.judgments(a),
            "scan" => {
                let d = self
                    .store()
                    .decision(&s(a, "decision"))
                    .ok_or(user("error.not_found"))?;
                Ok(json!({ "started": self.start_scan(d) }))
            }
            "judge" => self.judge(a),
            "add_choice" => {
                let store = self.store();
                let mut d = store
                    .decision(&s(a, "decision"))
                    .ok_or(user("error.not_found"))?;
                let c = s(a, "choice");
                if c.is_empty() || c.chars().count() > 40 {
                    return Err(user("error.bad_choice"));
                }
                if !d.choices.contains(&c) {
                    if d.choices.len() >= 12 {
                        return Err(user("error.too_many_choices"));
                    }
                    d.choices.push(c);
                    d.updated_at = now();
                    store.put_decision(&d).map_err(|e| (-32603, e))?;
                }
                Ok(json!(d))
            }
            "format_value" => Ok(
                json!({ "text": format_value(a["value"].as_f64().unwrap_or(0.0), &s(a, "unit"), &opt(a, "lang").unwrap_or_else(|| self.lang())) }),
            ),
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    // ---------- overview ----------

    fn scope(&self) -> Scope {
        self.store()
            .kv_get("scope")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    fn overview(&self) -> Value {
        let store = self.store();
        let decisions: Vec<Value> = store
            .decisions()
            .into_iter()
            .map(|d| {
                let pending = store.count(&d.id, true);
                let mut v = json!(d);
                v["pending"] = json!(pending);
                v
            })
            .collect();
        json!({ "scope": self.scope(), "decisions": decisions, "lang": self.lang() })
    }

    // ---------- recommendations ----------

    fn alert_ref(v: &Value) -> AlertRef {
        AlertRef {
            id: s(v, "id"),
            title: s(v, "title"),
            kind: s(v, "kind"),
            at: s(v, "at"),
            text: s(v, "text"),
            status: s(v, "status"),
        }
    }

    fn start(self: &Arc<Self>, a: &Value, kind: &str) -> Rpc {
        let mut src = Source {
            metric: s(a, "metric"),
            question: engine::clip(&s(a, "question"), 1000),
            extra_metrics: str_list(&a["extra_metrics"]),
            ..Default::default()
        };
        if let Some(alert) = opt(a, "alert") {
            let v = self
                .host
                .call("alert", "alert", json!({ "id": alert }))
                .map_err(user)?;
            if src.metric.is_empty() {
                src.metric = v["items"][0]["metric"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
            }
            src.alert = Some(Self::alert_ref(&v));
        }
        if src.alert.is_none() && src.metric.is_empty() && src.question.is_empty() {
            return Err(user("error.need_input"));
        }
        let scope: Scope = if a["scope"].is_object() {
            serde_json::from_value(a["scope"].clone()).map_err(|_| user("error.bad_scope"))?
        } else {
            self.scope()
        };
        let store = self.store();
        let _ = store.kv_put("scope", &json!(scope));
        let rec = Rec {
            id: new_id(),
            kind: kind.into(),
            at: now(),
            status: "running".into(),
            source: src,
            scope,
            origin: "screen".into(),
            lang: self.lang(),
            ..Default::default()
        };
        store.put_rec(&rec).map_err(|e| (-32603, e))?;
        let app = self.clone();
        let r = rec.clone();
        thread::spawn(move || app.run_rec(r));
        Ok(json!(rec))
    }

    /// Gathers evidence, asks the model and keeps what passes the checks.
    pub fn run_rec(&self, mut rec: Rec) {
        let store = self.store();
        rec.status = "running".into();
        rec.lang = self.lang();
        let _ = store.put_rec(&rec);
        match self.produce(&mut rec) {
            Ok(()) => {
                let kept = if rec.kind == "ideas" {
                    rec.ideas.len()
                } else {
                    rec.options.len()
                };
                rec.status = if kept == 0 {
                    "empty".into()
                } else {
                    "done".into()
                };
                rec.error = None;
            }
            Err(e) => {
                rec.status = "error".into();
                rec.error = Some(e);
            }
        }
        rec.done_at = Some(now());
        let _ = store.put_rec(&rec);
        if rec.origin == "mcp" && rec.status != "error" {
            let title = rec
                .context
                .as_ref()
                .map(|c| c.title.clone())
                .unwrap_or_default();
            self.host
                .notice("notice.ready", json!({ "title": title }), "info");
        }
    }

    fn produce(&self, rec: &mut Rec) -> Result<(), String> {
        let texts = self.texts();
        let lang = rec.lang.clone();
        let w = W {
            texts: &texts,
            lang: &lang,
        };
        let (pool, ctx, ctx_texts, input) = self.gather(rec, &w)?;
        rec.context = Some(ctx);
        let (system, schema) = if rec.kind == "ideas" {
            (engine::IDEAS_SYSTEM, engine::ideas_schema())
        } else {
            (engine::RECOMMEND_SYSTEM, engine::options_schema())
        };
        let v = self
            .host
            .model_json(&self.model(), system, &input, &schema, 90)
            .map_err(|_| "error.model".to_string())?;
        if rec.kind == "ideas" {
            let (ideas, dropped) = engine::ideas_from(&v, &pool, &ctx_texts);
            rec.ideas = ideas;
            rec.dropped = dropped;
        } else {
            let (options, dropped) = engine::options_from(&v, &pool, &ctx_texts);
            rec.options = options;
            rec.dropped = dropped;
        }
        Ok(())
    }

    fn gather(
        &self,
        rec: &mut Rec,
        w: &W,
    ) -> Result<(Vec<Ev>, Context, Vec<String>, Value), String> {
        let mut pool: Vec<Ev> = vec![];
        let mut ctx = Context::default();
        let mut ctx_texts: Vec<String> = vec![rec.source.question.clone()];
        rec.skipped.clear();

        // The alert, read again so a run queued over MCP gets its title and numbers.
        let mut alert = Value::Null;
        if let Some(a) = rec.source.alert.clone() {
            match self.host.call("alert", "alert", json!({ "id": a.id })) {
                Ok(v) => {
                    rec.source.alert = Some(Self::alert_ref(&v));
                    alert = v;
                }
                Err(e) if a.title.is_empty() => return Err(e),
                Err(_) => {}
            }
            let a = rec.source.alert.clone().unwrap_or_default();
            ctx.title = a.title.clone();
            ctx_texts.push(a.text.clone());
            ctx_texts.extend(str_list(&alert["summary"]));
            if rec.source.metric.is_empty() {
                rec.source.metric = alert["items"][0]["metric"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
            }
        }
        let item = &alert["items"][0];
        let end = item["t"]
            .as_str()
            .or(alert["period"].as_str())
            .and_then(engine::date_of)
            .unwrap_or_else(|| (Local::now() - CDuration::days(1)).date_naive());
        let mut grain = alert["grain"].as_str().unwrap_or_default().to_string();
        let filters = alert["filters"].clone();
        let filters = if filters.is_array() {
            filters
        } else {
            json!([])
        };

        // Metrics.
        let mut metric_ok = false;
        if !rec.source.metric.is_empty() && rec.scope.metrics {
            if grain.is_empty()
                && let Ok(def) = self.dl("metric", json!({ "id": rec.source.metric }))
            {
                grain = def["grain"].as_str().unwrap_or("day").to_string();
            }
            let win = engine::windows(&grain, end);
            ctx.from = win.cur_from.to_string();
            ctx.to = win.cur_to.to_string();
            match self.metric_facts(&rec.source.metric, &filters, &win, true) {
                Ok((facts, name)) => {
                    rec.source.metric_name = name.clone();
                    if ctx.title.is_empty() {
                        ctx.title = name.clone();
                    }
                    ctx_texts.push(name);
                    pool.extend(engine::metric_evidence(&facts, w, pool.len() + 1));
                    metric_ok = true;
                }
                Err(_) => rec.skipped.push("metrics".into()),
            }
            for extra in rec.source.extra_metrics.clone().iter().take(4) {
                if let Ok((facts, _)) = self.metric_facts(extra, &json!([]), &win, false) {
                    pool.extend(engine::metric_evidence(&facts, w, pool.len() + 1));
                }
            }
        }
        // Without metric values the alert's own numbers still count as evidence.
        if !metric_ok && item.is_object() {
            let facts = MetricFacts {
                name: s(item, "name"),
                unit: s(item, "unit"),
                target: item["target"].as_f64(),
                cur: item["value"].as_f64(),
                prev: item["prev"].as_f64(),
                breakdowns: vec![],
            };
            if rec.source.metric_name.is_empty() {
                rec.source.metric_name = facts.name.clone();
            }
            pool.extend(engine::metric_evidence(&facts, w, pool.len() + 1));
            if ctx.from.is_empty() {
                let win = engine::windows(&grain, end);
                ctx.from = win.cur_from.to_string();
                ctx.to = win.cur_to.to_string();
            }
        }
        if ctx.title.is_empty() {
            ctx.title = if rec.source.metric_name.is_empty() {
                engine::clip(&rec.source.question, 80)
            } else {
                rec.source.metric_name.clone()
            };
        }
        ctx_texts.push(ctx.from.clone());
        ctx_texts.push(ctx.to.clone());
        ctx.chips = pool.iter().take(6).map(|e| e.ev.clone()).collect();

        let query: String = [
            rec.source.question.as_str(),
            ctx.title.as_str(),
            rec.source.metric_name.as_str(),
        ]
        .iter()
        .filter(|x| !x.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");

        // Documents.
        if rec.scope.docs_all || !rec.scope.docs.is_empty() {
            let mut args = json!({ "query": query, "limit": 6 });
            if !rec.scope.docs_all {
                args["scopes"] = json!(rec.scope.docs);
            }
            match self.host.call("docs", "search", args) {
                Ok(v) => {
                    for (i, r) in v["results"].as_array().into_iter().flatten().enumerate() {
                        let source = s(r, "source");
                        let loc = s(r, "loc");
                        let label =
                            if loc.is_empty() || loc.starts_with("p:") || loc.starts_with("r:") {
                                source.clone()
                            } else {
                                format!("{source} {loc}")
                            };
                        pool.push(engine::doc_ev(
                            format!("d{}", i + 1),
                            label,
                            source,
                            s(r, "text"),
                            false,
                        ));
                    }
                }
                Err(_) => rec.skipped.push("docs".into()),
            }
        }

        // App knowledge (`memory:read`, approved the first time it is used).
        if rec.scope.knowledge {
            match self.host.app(
                "knowledge.search",
                json!({ "query": query, "q": query, "limit": 4 }),
            ) {
                Ok(r) => {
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
                    for (i, v) in list.iter().take(4).enumerate() {
                        let text = pick(v, &["text", "snippet", "content", "summary", "body"]);
                        if text.is_empty() {
                            continue;
                        }
                        let title = pick(v, &["title", "name", "label"]);
                        let id = pick(v, &["id", "ref", "path"]);
                        pool.push(engine::doc_ev(
                            format!("k{}", i + 1),
                            if title.is_empty() {
                                engine::clip(&text, 40)
                            } else {
                                title
                            },
                            format!("memory:{id}"),
                            text,
                            true,
                        ));
                    }
                }
                Err(_) => rec.skipped.push("knowledge".into()),
            }
        }

        if pool.is_empty() {
            return Err("error.no_evidence".into());
        }
        let input = json!({
            "language": w.lang,
            "goal": rec.source.question,
            "alert": rec.source.alert.as_ref().map(|a| json!({ "title": a.title, "text": a.text, "summary": alert["summary"] })),
            "metric": rec.source.metric_name,
            "period": { "from": ctx.from, "to": ctx.to },
            "evidence": engine::evidence_input(&pool),
        });
        Ok((pool, ctx, ctx_texts, input))
    }

    /// The metric's value in the window and the one before, and the groups that moved most.
    fn metric_facts(
        &self,
        metric: &str,
        filters: &Value,
        win: &Win,
        breakdown: bool,
    ) -> Result<(MetricFacts, String), String> {
        let def = self.dl("metric", json!({ "id": metric }))?;
        let id = s(&def, "id");
        let name = s(&def, "name");
        let q = |from: chrono::NaiveDate, to: chrono::NaiveDate, by: Option<&str>| {
            let mut a = json!({ "metric": id, "from": from.to_string(), "to": to.to_string(), "grain": win.grain, "filters": filters });
            if let Some(b) = by {
                a["by"] = json!(b);
            }
            self.dl("query", a)
        };
        let cur = q(win.cur_from, win.cur_to, None)?;
        let prev = q(win.prev_from, win.prev_to, None).ok();
        let mut facts = MetricFacts {
            name: name.clone(),
            unit: s(&def, "unit"),
            target: def["target"].as_f64(),
            cur: cur["total"].as_f64(),
            prev: prev.as_ref().and_then(|p| p["total"].as_f64()),
            breakdowns: vec![],
        };
        if breakdown {
            // A derived metric cannot be split; its first part (the numerator of a ratio) can.
            let (bd_def, prefix) = match def["derived"]["a"].as_str() {
                Some(a) if def["calc"] == "derived" => {
                    match self.dl("metric", json!({ "id": a })) {
                        Ok(d) => (d, Some(s(&def, "a_name"))),
                        Err(_) => (Value::Null, None),
                    }
                }
                _ => (def.clone(), None),
            };
            let bd_id = s(&bd_def, "id");
            let bd_kind = s(&bd_def, "kind");
            let bq = |from: chrono::NaiveDate, to: chrono::NaiveDate, by: &str| {
                self.dl("query", json!({ "metric": bd_id, "from": from.to_string(), "to": to.to_string(), "grain": win.grain, "filters": filters, "by": by }))
            };
            let fields = if bd_def.is_object() {
                self.breakdown_fields(&bd_def)
            } else {
                vec![]
            };
            // A field held to one value by a filter has nothing to split.
            let single: HashSet<String> = filters
                .as_array()
                .into_iter()
                .flatten()
                .chain(bd_def["filters"].as_array().into_iter().flatten())
                .filter(|f| {
                    (f["op"] == "eq" || f["op"] == "in")
                        && f["values"].as_array().is_some_and(|v| v.len() == 1)
                })
                .map(|f| s(f, "field"))
                .collect();
            for (field, label) in fields
                .into_iter()
                .filter(|(f, _)| !single.contains(f))
                .take(3)
            {
                let (Ok(c), Ok(p)) = (
                    bq(win.cur_from, win.cur_to, &field),
                    bq(win.prev_from, win.prev_to, &field),
                ) else {
                    continue;
                };
                let label = match &prefix {
                    Some(pre) if !pre.is_empty() => format!("{pre} {label}"),
                    _ => label,
                };
                let add = engine::additive(&bd_kind);
                let list = engine::movers(
                    &engine::group_totals(&c["series"], add),
                    &engine::group_totals(&p["series"], add),
                    2,
                );
                if !list.is_empty() {
                    facts.breakdowns.push((label, s(&bd_def, "unit"), list));
                }
            }
        }
        Ok((facts, name))
    }

    /// Fields to split a metric by: its own `by`, then AI categories and category properties of its object.
    fn breakdown_fields(&self, def: &Value) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = vec![];
        let object = self.dl("objects", json!({})).ok().and_then(|v| {
            v["objects"]
                .as_array()
                .and_then(|a| a.iter().find(|o| o["id"] == def["object"]).cloned())
        });
        let name_of = |field: &str| -> String {
            let Some(o) = &object else {
                return field.to_string();
            };
            if let Some(id) = field.strip_prefix("ai:") {
                return o["ai_properties"]
                    .as_array()
                    .and_then(|a| a.iter().find(|p| p["id"] == id))
                    .and_then(|p| p["name"].as_str())
                    .unwrap_or(field)
                    .to_string();
            }
            o["properties"]
                .as_array()
                .and_then(|a| a.iter().find(|p| p["column"] == field))
                .and_then(|p| p["name"].as_str())
                .unwrap_or(field)
                .to_string()
        };
        let mut push = |f: String| {
            if !f.is_empty() && !out.iter().any(|x| x.0 == f) {
                let n = name_of(&f);
                out.push((f, n));
            }
        };
        for f in str_list(&def["by"]) {
            push(f);
        }
        if let Some(o) = &object {
            for p in o["ai_properties"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["kind"] == "classify")
            {
                push(format!("ai:{}", s(p, "id")));
            }
            for p in o["properties"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["kind"] == "category")
            {
                push(s(p, "column"));
            }
        }
        out
    }

    fn update_option(&self, a: &Value) -> Rpc {
        let store = self.store();
        let mut rec = store.rec(&s(a, "rec")).ok_or(user("error.not_found"))?;
        let n = a["n"].as_u64().unwrap_or(0) as u32;
        let o = rec
            .options
            .iter_mut()
            .find(|o| o.n == n)
            .ok_or(user("error.not_found"))?;
        let p = if a["option"].is_object() {
            &a["option"]
        } else {
            a
        };
        let mut changed = false;
        if let Some(t) = p["title"].as_str() {
            let t = t.trim();
            if t.is_empty() {
                return Err(user("error.need_title"));
            }
            changed |= o.title != t;
            o.title = engine::clip(t, 120);
        }
        for (k, field) in [
            ("why", &mut o.why),
            ("effect", &mut o.effect),
            ("risk", &mut o.risk),
        ] {
            if let Some(v) = p[k].as_str() {
                changed |= field.as_str() != v.trim();
                *field = engine::clip(v, 600);
            }
        }
        if let Some(list) = p["steps"].as_array() {
            let steps: Vec<Step> = list
                .iter()
                .filter_map(|x| {
                    let (text, on) = match x {
                        Value::String(t) => (t.trim().to_string(), true),
                        _ => (s(x, "text"), x["on"].as_bool().unwrap_or(true)),
                    };
                    (!text.is_empty()).then(|| Step {
                        text: engine::clip(&text, 300),
                        on,
                    })
                })
                .take(10)
                .collect();
            changed |= steps
                .iter()
                .map(|x| &x.text)
                .ne(o.steps.iter().map(|x| &x.text));
            o.steps = steps;
        }
        if changed {
            o.edited = true;
        }
        store.put_rec(&rec).map_err(|e| (-32603, e))?;
        Ok(json!(rec))
    }

    fn capture(&self, text: String) -> Result<Option<String>, String> {
        let r = self
            .host
            .app("app.capture", crate::util::capture_args(&text))
            .map_err(|e| {
                if e.to_lowercase().contains("forbidden") {
                    "error.task_forbidden".to_string()
                } else {
                    "error.task_failed".to_string()
                }
            })?;
        Ok(r["ref"]
            .as_str()
            .or(r["id"].as_str())
            .or(r["item"]["ref"].as_str())
            .map(String::from))
    }

    fn make_task(&self, a: &Value) -> Rpc {
        let store = self.store();
        let mut rec = store.rec(&s(a, "rec")).ok_or(user("error.not_found"))?;
        let n = a["n"].as_u64().unwrap_or(0) as u32;
        let texts = self.texts();
        let lang = self.lang();
        let w = W {
            texts: &texts,
            lang: &lang,
        };
        if rec.kind == "ideas" {
            let i = rec
                .ideas
                .iter_mut()
                .find(|i| i.n == n)
                .ok_or(user("error.not_found"))?;
            let r = self.capture(engine::idea_task_text(i, &w)).map_err(user)?;
            i.task = Some(r.unwrap_or_default());
            i.task_at = Some(now());
        } else {
            let o = rec
                .options
                .iter_mut()
                .find(|o| o.n == n)
                .ok_or(user("error.not_found"))?;
            let r = self
                .capture(engine::option_task_text(o, &w))
                .map_err(user)?;
            o.task = Some(r.unwrap_or_default());
            o.task_at = Some(now());
        }
        store.put_rec(&rec).map_err(|e| (-32603, e))?;
        Ok(json!(rec))
    }

    // ---------- repeat decisions ----------

    fn object_of(&self, object: &str) -> Result<Value, (i64, String)> {
        let v = self.dl("objects", json!({})).map_err(user)?;
        v["objects"]
            .as_array()
            .and_then(|a| {
                a.iter()
                    .find(|o| {
                        o["id"].as_str() == Some(object) || o["name"].as_str() == Some(object)
                    })
                    .cloned()
            })
            .ok_or(user("error.no_object"))
    }

    fn object_fields(&self, object: &str) -> Rpc {
        let o = self.object_of(object)?;
        let oid = s(&o, "id");
        let p = self
            .dl("preview", json!({ "object": oid, "limit": 1 }))
            .map_err(user)?;
        let props = o["properties"].as_array().cloned().unwrap_or_default();
        let name_of = |col: &str| {
            props
                .iter()
                .find(|p| p["column"] == col)
                .and_then(|p| p["name"].as_str())
                .unwrap_or(col)
                .to_string()
        };
        let mut columns: Vec<Value> = p["columns"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                let f = s(c, "name");
                json!({ "field": f, "name": name_of(&f), "kind": c["kind"] })
            })
            .collect();
        let ais = o["ai_properties"].as_array().cloned().unwrap_or_default();
        for p in &ais {
            columns.push(json!({ "field": format!("ai:{}", s(p, "id")), "name": p["name"], "kind": "category" }));
        }
        let mut filters = vec![];
        let cats: Vec<(String, String)> = props
            .iter()
            .filter(|p| p["kind"] == "category")
            .take(8)
            .map(|p| (s(p, "column"), s(p, "name")))
            .chain(
                ais.iter()
                    .filter(|p| {
                        ["classify", "sentiment", "yesno"]
                            .contains(&p["kind"].as_str().unwrap_or_default())
                    })
                    .take(4)
                    .map(|p| (format!("ai:{}", s(p, "id")), s(p, "name"))),
            )
            .collect();
        for (field, name) in cats {
            let Ok(d) = self.dl(
                "distinct",
                json!({ "object": oid, "field": field, "limit": 30 }),
            ) else {
                continue;
            };
            let values: Vec<Value> = d["values"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v["value"].as_str().map(|s| json!(s)))
                        .collect()
                })
                .unwrap_or_default();
            if !values.is_empty() {
                filters.push(json!({ "field": field, "name": if name.is_empty() { field.clone() } else { name }, "values": values }));
            }
        }
        Ok(
            json!({ "object": oid, "object_name": o["name"], "key": o["key"], "time": o["time"], "columns": columns, "filters": filters }),
        )
    }

    fn save_decision(&self, a: &Value) -> Rpc {
        let mut d: Decision =
            serde_json::from_value(a.clone()).map_err(|_| user("error.bad_decision"))?;
        d.name = d.name.trim().to_string();
        if d.name.is_empty() {
            return Err(user("error.need_name"));
        }
        if d.object.trim().is_empty() {
            return Err(user("error.need_object"));
        }
        let mut seen = HashSet::new();
        d.choices = d
            .choices
            .iter()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty() && seen.insert(c.clone()))
            .take(12)
            .collect();
        if d.choices.len() < 2 {
            return Err(user("error.need_choices"));
        }
        d.show.truncate(3);
        d.show_labels.truncate(3);
        d.guide = engine::clip(&d.guide, 2000);
        let o = self.object_of(&d.object)?;
        d.object = s(&o, "id");
        d.object_name = s(&o, "name");
        d.filters.retain(|f| {
            !f.field.is_empty() && (!f.values.is_empty() || f.op == "empty" || f.op == "not_empty")
        });
        let store = self.store();
        let at = now();
        if d.id.is_empty() {
            d.id = new_id();
            d.created_at = at.clone();
            d.last_scan = None;
        } else {
            let old = store.decision(&d.id).ok_or(user("error.not_found"))?;
            d.created_at = old.created_at;
            // A new object or filter means a new set of records: look again soon.
            d.last_scan = if old.object == d.object && old.filters == d.filters {
                old.last_scan
            } else {
                None
            };
            d.scan_error = old.scan_error;
        }
        d.updated_at = at;
        store.put_decision(&d).map_err(|e| (-32603, e))?;
        Ok(json!(d))
    }

    fn judgments(&self, a: &Value) -> Rpc {
        let store = self.store();
        let d = store
            .decision(&s(a, "decision"))
            .ok_or(user("error.not_found"))?;
        let limit = a["limit"].as_u64().unwrap_or(100).clamp(1, 500) as usize;
        let items = if s(a, "status") == "decided" {
            store.decided(&d.id, limit)
        } else {
            store.pending(&d.id, limit)
        };
        let recent = store.decided(&d.id, 50);
        let acc = engine::accuracy(&recent).map(|(pct, n)| json!({ "pct": pct, "n": n }));
        let running = lock(&self.scanning).contains(&d.id);
        Ok(json!({
            "decision": d,
            "items": items,
            "counts": { "pending": store.count(&d.id, true), "decided": store.count(&d.id, false) },
            "accuracy": acc,
            "running": running,
        }))
    }

    fn judge(&self, a: &Value) -> Rpc {
        let store = self.store();
        let d = store
            .decision(&s(a, "decision"))
            .ok_or(user("error.not_found"))?;
        let mut j = store
            .judgment(&d.id, &s(a, "key"))
            .ok_or(user("error.not_found"))?;
        let choice = s(a, "choice");
        if !d.choices.contains(&choice) {
            return Err(user("error.bad_choice"));
        }
        j.status = engine::judged_status(&j, &choice).into();
        j.chosen = Some(choice);
        j.decided_at = Some(now());
        store.put_judgment(&j).map_err(|e| (-32603, e))?;
        Ok(json!(j))
    }

    /// Starts a scan in the background unless one is running. Returns whether it started.
    fn start_scan(self: &Arc<Self>, d: Decision) -> bool {
        if !lock(&self.scanning).insert(d.id.clone()) {
            return false;
        }
        let app = self.clone();
        thread::spawn(move || {
            let id = d.id.clone();
            app.scan(d);
            lock(&app.scanning).remove(&id);
        });
        true
    }

    /// Looks at the newest records and asks the model about the ones not seen yet, with the person's
    /// latest choices as examples.
    pub fn scan(&self, d: Decision) {
        let store = self.store();
        let result = (|| -> Result<(), String> {
            let o = self.object_of(&d.object).map_err(|e| e.1)?;
            let key = s(&o, "key");
            let time = s(&o, "time");
            let mut args =
                json!({ "object": d.object, "filters": d.filters, "limit": SCAN_RECORDS });
            if !time.is_empty() {
                args["sort"] = json!({ "field": time, "dir": "desc" });
            }
            let r = self.dl("records", args)?;
            let known = store.known_keys(&d.id);
            let fresh: Vec<(String, Value)> = r["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| (value_text(&row[&key]), row.clone()))
                .filter(|(k, _)| !k.is_empty() && !known.contains(k))
                .collect();
            if fresh.is_empty() {
                return Ok(());
            }
            let examples = store.decided(&d.id, 30);
            let lang = self.lang();
            for chunk in fresh.chunks(JUDGE_BATCH) {
                let input = engine::judge_input(&d, &examples, chunk, &lang);
                let v = self
                    .host
                    .model_json(
                        &self.model(),
                        engine::JUDGE_SYSTEM,
                        &input,
                        &engine::judge_schema(),
                        90,
                    )
                    .map_err(|_| "error.model".to_string())?;
                let keys: Vec<String> = chunk.iter().map(|(k, _)| k.clone()).collect();
                let sug = engine::suggestions_from(&v, &d.choices, &keys);
                for (k, row) in chunk {
                    // Records the model skipped are asked again next time.
                    let Some(sg) = sug.get(k) else { continue };
                    let j = Judgment {
                        decision: d.id.clone(),
                        key: k.clone(),
                        at: value_text(&row[&time]),
                        row: row.clone(),
                        status: "pending".into(),
                        suggested: Some(sg.clone()),
                        ..Default::default()
                    };
                    store.put_judgment(&j)?;
                }
            }
            Ok(())
        })();
        if let Some(mut fresh) = store.decision(&d.id) {
            fresh.last_scan = Some(now());
            fresh.scan_error = result.err();
            let _ = store.put_decision(&fresh);
        }
    }

    // ---------- tick ----------

    fn tick(self: &Arc<Self>, at: DateTime<Utc>) {
        if self.ticking.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = self.clone();
        thread::spawn(move || {
            let store = app.store();
            for r in store.recs_with_status("queued") {
                app.run_rec(r);
            }
            for d in store.decisions() {
                let due = d
                    .last_scan
                    .as_deref()
                    .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                    .is_none_or(|t| {
                        at.signed_duration_since(t.with_timezone(&Utc))
                            >= CDuration::minutes(SCAN_EVERY_MIN)
                    });
                if due && lock(&app.scanning).insert(d.id.clone()) {
                    let id = d.id.clone();
                    app.scan(d);
                    lock(&app.scanning).remove(&id);
                }
            }
            app.ticking.store(false, Ordering::SeqCst);
        });
    }
}
