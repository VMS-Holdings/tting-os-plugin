//! Host JSON-RPC: dashboards, record search, metric analysis, questions, chart notes and exports.
//! Metric numbers always come from the data section; this one keeps layouts, views and exports.
use crate::board::calc::{self, Dl, find_metric, num};
use crate::board::filters;
use crate::board::i18n::{Messages, delta_text};
use crate::board::layout::{self, Dashboard, Panel};
use crate::board::period::{self, GRAINS, Range};
use crate::board::store::{Docs, Store};
use crate::board::util::{base64_decode, csv, safe_name, zip};
use crate::link::Link;
use crate::rpc::{NOT_FOUND, Rpc, lock, s, user};
use crate::util::{clip, format_value, new_id, now, write_atomic};
use chrono::Local;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const METHODS: [&str; 30] = [
    "overview",
    "new_dashboard",
    "save_dashboard",
    "duplicate_dashboard",
    "delete_dashboard",
    "board",
    "panel",
    "explain",
    "ask",
    "records",
    "record_stats",
    "nl_filter",
    "views",
    "save_view",
    "delete_view",
    "analyze",
    "drill",
    "analysis_summary",
    "pin",
    "today",
    "exports",
    "export_panel_csv",
    "export_dashboard_csv",
    "export_records_csv",
    "save_png",
    "fields",
    "distinct",
    "metrics",
    "default_panels",
    "format_value",
];

#[derive(Clone, Default)]
struct Env {
    dir: PathBuf,
    data: PathBuf,
    db: PathBuf,
    lang: String,
    config: Value,
}

/// When the metric and object lists were read, and the two lists.
type Catalog = Option<(Instant, Vec<Value>, Vec<Value>)>;

pub struct App {
    pub host: Link,
    env: RwLock<Env>,
    catalog: Mutex<Catalog>,
}

impl Dl for App {
    fn call(&self, method: &str, args: Value) -> Result<Value, String> {
        self.host.call("data", method, args)
    }
}

fn dashboard(name: &str, mut panels: Vec<Panel>) -> Dashboard {
    layout::normalize(&mut panels, None);
    let at = now();
    Dashboard {
        id: new_id(),
        name: clip(name, 60),
        panels,
        created_at: at.clone(),
        updated_at: at,
    }
}

/// Grain, range and comparison from screen arguments.
pub struct Period {
    pub grain: String,
    pub range: Range,
    pub cmp: Option<Range>,
    pub compare: String,
}

pub fn period_of(a: &Value, today: chrono::NaiveDate) -> Period {
    let grain = a["grain"]
        .as_str()
        .filter(|g| GRAINS.contains(g))
        .unwrap_or("day")
        .to_string();
    let preset = a["preset"].as_str().unwrap_or_default();
    let range = period::resolve(
        preset,
        a["from"].as_str().unwrap_or_default(),
        a["to"].as_str().unwrap_or_default(),
        &grain,
        today,
    );
    let compare = a["compare"]
        .as_str()
        .filter(|c| ["previous", "year", "none"].contains(c))
        .unwrap_or("previous")
        .to_string();
    Period {
        cmp: range.compare(&compare),
        grain,
        range,
        compare,
    }
}

fn today() -> chrono::NaiveDate {
    Local::now().date_naive()
}

fn range_json(r: &Range) -> Value {
    json!({ "from": r.start_ymd(), "to": r.end_ymd() })
}

impl App {
    pub fn new(host: Link) -> Self {
        App {
            host,
            env: RwLock::new(Env::default()),
            catalog: Mutex::new(None),
        }
    }

    fn env(&self) -> Env {
        self.env.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn store(&self) -> Store {
        let e = self.env();
        Store::new(&e.data, &e.db)
    }

    fn lang(&self) -> String {
        self.env().lang
    }

    fn messages(&self) -> Messages {
        let e = self.env();
        Messages::load(&e.dir, &e.lang)
    }

    fn model(&self) -> String {
        self.env().config["model"]
            .as_str()
            .unwrap_or("auto")
            .to_string()
    }

    /// Metrics and objects of the data section, read again after 5 seconds.
    fn catalog(&self) -> Result<(Vec<Value>, Vec<Value>), String> {
        if let Some((at, m, o)) = lock(&self.catalog).as_ref()
            && at.elapsed() < Duration::from_secs(5)
        {
            return Ok((m.clone(), o.clone()));
        }
        let m = Dl::call(self, "metrics", json!({}))?["metrics"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let o = Dl::call(self, "objects", json!({}))?["objects"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        *lock(&self.catalog) = Some((Instant::now(), m.clone(), o.clone()));
        Ok((m, o))
    }

    pub fn handle(self: &Arc<Self>, method: &str, p: &Value) -> Rpc {
        match method {
            "activate" => self.activate(&p["host"]),
            "call" => self.call(p["method"].as_str().unwrap_or_default(), &p["args"]),
            "tick" => Ok(Value::Null),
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
        std::fs::create_dir_all(self.env().data).map_err(|e| (-32603, e.to_string()))?;
        self.store()
            .conn()
            .map_err(|e| (-32603, format!("storage: {e}")))?;
        self.store().exports_interrupted();
        Ok(Value::Null)
    }

    pub fn call(self: &Arc<Self>, method: &str, a: &Value) -> Rpc {
        let id = s(a, "id");
        let dl = |e: String| {
            if e.starts_with("error.") || e.starts_with("data.") {
                user(e)
            } else {
                (-32603, e)
            }
        };
        match method {
            "overview" => self.overview().map_err(dl),
            "metrics" => self
                .catalog()
                .map(|(m, o)| json!({ "metrics": m, "objects": o }))
                .map_err(dl),
            "new_dashboard" => self.new_dashboard(a).map_err(dl),
            "save_dashboard" => self.save_dashboard(a),
            "duplicate_dashboard" => self.duplicate_dashboard(&id),
            "delete_dashboard" => {
                self.store()
                    .delete(Docs::Dashboards, &id)
                    .map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            "default_panels" => {
                let (m, o) = self.catalog().map_err(dl)?;
                Ok(json!({ "panels": layout::default_panels(&m, &o) }))
            }
            "board" => self.board(a).map_err(dl),
            "panel" => self.panel(a).map_err(dl),
            "explain" => self.explain(a).map_err(dl),
            "ask" => self.ask(&s(a, "question")).map_err(dl),
            "fields" => self.fields(&s(a, "object")).map_err(dl),
            "distinct" => Dl::call(self.as_ref(), "distinct", a.clone()).map_err(dl),
            "records" => self.records(a).map_err(dl),
            "record_stats" => self.record_stats(a).map_err(dl),
            "nl_filter" => self.nl_filter(a).map_err(dl),
            "views" => self.views().map_err(dl),
            "save_view" => self.save_view(a),
            "delete_view" => {
                self.store()
                    .delete(Docs::Views, &id)
                    .map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            "analyze" => self.analyze(a).map_err(dl),
            "drill" => self.drill(a).map_err(dl),
            "analysis_summary" => self.analysis_summary(a).map_err(dl),
            "pin" => {
                let metric = s(a, "metric");
                self.store()
                    .set_pin(&metric, a["on"].as_bool().unwrap_or(true))
                    .map_err(|e| (-32603, e))?;
                Ok(json!({ "pins": self.store().pins() }))
            }
            "today" => self.today_cards().map_err(dl),
            "exports" => Ok(json!({ "exports": self.store().exports(10) })),
            "export_panel_csv" => self.export_panel_csv(a).map_err(dl),
            "export_dashboard_csv" => self.export_dashboard_csv(a),
            "export_records_csv" => self.export_records_csv(a),
            "save_png" => self.save_png(a),
            "format_value" => Ok(
                json!({ "text": format_value(num(&a["value"]).unwrap_or(f64::NAN), a["unit"].as_str().unwrap_or_default(), a["lang"].as_str().unwrap_or(&self.lang())) }),
            ),
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    // ---------- dashboards ----------

    fn dashboards(&self) -> Vec<Dashboard> {
        self.store().list(Docs::Dashboards)
    }

    fn overview(&self) -> Result<Value, String> {
        let catalog = self.catalog();
        let (metrics, objects, error) = match catalog {
            Ok((m, o)) => (m, o, Value::Null),
            Err(e) => (vec![], vec![], json!(e)),
        };
        let store = self.store();
        if store.list::<Dashboard>(Docs::Dashboards).is_empty() && !metrics.is_empty() {
            let name = self.messages().t("default.dashboard", &[]);
            let d = dashboard(&name, layout::default_panels(&metrics, &objects));
            store.put_first(Docs::Dashboards, &d.id, &d)?;
        }
        let views: Vec<Value> = store.list(Docs::Views);
        Ok(json!({
            "dashboards": self.dashboards(), "views": views, "metrics": metrics, "objects": objects,
            "pins": store.pins(), "exports": store.exports(10), "lang": self.lang(), "error": error, "today": period::ymd(today()),
        }))
    }

    fn make_dashboard(&self, name: &str, panels: Vec<Panel>) -> Result<Dashboard, String> {
        let d = dashboard(name, panels);
        self.store().put(Docs::Dashboards, &d.id, &d)?;
        Ok(d)
    }

    fn new_dashboard(&self, a: &Value) -> Result<Value, String> {
        let (m, o) = self.catalog()?;
        let n = self.dashboards().len() + 1;
        let name = Some(s(a, "name"))
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| {
                self.messages()
                    .t("default.new_name", &[("n", &n.to_string())])
            });
        Ok(json!({ "dashboard": self.make_dashboard(&name, layout::default_panels(&m, &o))? }))
    }

    fn save_dashboard(&self, a: &Value) -> Rpc {
        let mut d: Dashboard = serde_json::from_value(a["dashboard"].clone())
            .map_err(|_| user("error.bad_dashboard"))?;
        let old: Option<Dashboard> = self.store().get(Docs::Dashboards, &d.id);
        let Some(old) = old else {
            return Err(user("error.not_found"));
        };
        d.name = clip(&d.name, 60);
        if d.name.is_empty() {
            d.name = old.name;
        }
        for p in d.panels.iter_mut().filter(|p| p.id.is_empty()) {
            p.id = new_id();
        }
        layout::normalize(&mut d.panels, a["moved"].as_str());
        d.created_at = old.created_at;
        d.updated_at = now();
        self.store()
            .put(Docs::Dashboards, &d.id, &d)
            .map_err(|e| (-32603, e))?;
        Ok(json!({ "dashboard": d }))
    }

    fn duplicate_dashboard(&self, id: &str) -> Rpc {
        let Some(mut d) = self.store().get::<Dashboard>(Docs::Dashboards, id) else {
            return Err(user("error.not_found"));
        };
        let original = d.id.clone();
        d.id = new_id();
        d.name = clip(
            &self.messages().t("default.copy_name", &[("name", &d.name)]),
            60,
        );
        for p in d.panels.iter_mut() {
            p.id = new_id();
        }
        d.created_at = now();
        d.updated_at = d.created_at.clone();
        self.store()
            .put_after(Docs::Dashboards, &d.id, &d, &original)
            .map_err(|e| (-32603, e))?;
        Ok(json!({ "dashboard": d }))
    }

    fn panel_data(
        &self,
        p: &Panel,
        metrics: &[Value],
        objects: &[Value],
        per: &Period,
    ) -> Result<Value, String> {
        let m = find_metric(metrics, &p.metric).ok_or("error.metric_gone")?;
        let (r, cmp) = (&per.range, per.cmp.as_ref());
        match p.kind.as_str() {
            "trend" => calc::trend(self, m, r, &per.grain, &p.opts.by, cmp),
            "breakdown" => {
                let prop = if p.prop.is_empty() {
                    first_split(m, objects).ok_or("error.no_property")?
                } else {
                    p.prop.clone()
                };
                calc::breakdown(self, m, r, &prop, &[], 8)
            }
            "table" => {
                let prop = if p.prop.is_empty() {
                    first_split(m, objects).ok_or("error.no_property")?
                } else {
                    p.prop.clone()
                };
                let mut ms = vec![m];
                ms.extend(p.metrics.iter().filter_map(|k| find_metric(metrics, k)));
                calc::table(self, &ms, r, cmp, &prop)
            }
            _ => calc::kpi(self, m, r, cmp, &per.grain),
        }
    }

    fn board(&self, a: &Value) -> Result<Value, String> {
        let per = period_of(a, today());
        let d: Dashboard = self
            .store()
            .get(Docs::Dashboards, &s(a, "id"))
            .ok_or("error.not_found")?;
        let (metrics, objects) = self.catalog()?;
        let results: Vec<(String, Value)> = thread::scope(|sc| {
            let jobs: Vec<_> = d
                .panels
                .iter()
                .map(|p| {
                    let (metrics, objects, per) = (&metrics, &objects, &per);
                    sc.spawn(move || (p.id.clone(), self.panel_data(p, metrics, objects, per)))
                })
                .collect();
            jobs.into_iter()
                .filter_map(|j| j.join().ok())
                .map(|(id, r)| (id, r.unwrap_or_else(|e| json!({ "error": e }))))
                .collect()
        });
        Ok(json!({
            "dashboard": d, "range": range_json(&per.range), "cmp": per.cmp.as_ref().map(range_json), "grain": per.grain,
            "panels": results.into_iter().collect::<serde_json::Map<String, Value>>(),
        }))
    }

    fn panel(&self, a: &Value) -> Result<Value, String> {
        let per = period_of(a, today());
        let p: Panel = serde_json::from_value(a["panel"].clone())
            .map_err(|_| "error.bad_dashboard".to_string())?;
        let (metrics, objects) = self.catalog()?;
        self.panel_data(&p, &metrics, &objects, &per)
    }

    // ---------- chart notes ----------

    fn explain(&self, a: &Value) -> Result<Value, String> {
        let per = period_of(a, today());
        let p: Panel = serde_json::from_value(a["panel"].clone())
            .map_err(|_| "error.bad_dashboard".to_string())?;
        let (metrics, objects) = self.catalog()?;
        let data = self.panel_data(&p, &metrics, &objects, &per)?;
        let facts = facts(&data);
        let input = json!({ "chart": strip_meta(&data), "facts": facts, "period": range_json(&per.range), "compare": per.cmp.as_ref().map(range_json),
            "grain": per.grain, "split_by": field_name(&objects, &p.opts.by), "property": field_name(&objects, &p.prop) });
        let schema = json!({
            "type": "object",
            "properties": {
                "summary": { "type": "array", "items": { "type": "string" }, "maxItems": 2 },
                "changes": { "type": "array", "maxItems": 3, "items": { "type": "object", "properties": {
                    "text": { "type": "string" }, "value": { "type": "string" }, "tone": { "type": "string", "enum": ["up", "down", "flat"] } },
                    "required": ["text", "value", "tone"], "additionalProperties": false } },
                "evidence": { "type": "array", "items": { "type": "string" }, "maxItems": 4 }
            },
            "required": ["summary", "changes", "evidence"], "additionalProperties": false
        });
        let system = format!(
            "You explain one dashboard chart to a busy reader. Write in {}. Use only numbers that appear in the input (chart or facts), \
             written the same way or rounded; never estimate, add up or invent numbers. summary: one or two short sentences. \
             changes: up to three notable changes, each one short line, with its number in value. evidence: up to four short labels \
             of data points you used, each with its number. No advice, no greetings, no markdown.",
            lang_name(&self.lang())
        );
        let out = self
            .host
            .model_json(&self.model(), &system, &input, &schema, 90)?;
        let mut allowed = Vec::new();
        calc::numbers_in(&input, &mut allowed);
        let lines = |v: &Value| -> (Vec<String>, usize) {
            let all: Vec<String> = v
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(|t| clip(t, 300)))
                .filter(|t| !t.is_empty())
                .collect();
            let n = all.len();
            let ok: Vec<String> = all
                .into_iter()
                .filter(|t| calc::grounded(t, &allowed))
                .collect();
            let dropped = n - ok.len();
            (ok, dropped)
        };
        let (summary, d1) = lines(&out["summary"]);
        let (evidence, d2) = lines(&out["evidence"]);
        let mut changes = Vec::new();
        let mut d3 = 0;
        for c in out["changes"].as_array().into_iter().flatten().take(3) {
            let (t, v) = (
                clip(c["text"].as_str().unwrap_or_default(), 200),
                clip(c["value"].as_str().unwrap_or_default(), 60),
            );
            if t.is_empty() || !calc::grounded(&t, &allowed) || !calc::grounded(&v, &allowed) {
                d3 += 1;
                continue;
            }
            changes.push(json!({ "text": t, "value": v, "tone": c["tone"] }));
        }
        if summary.is_empty() && changes.is_empty() {
            return Err("error.explain_empty".into());
        }
        Ok(
            json!({ "summary": summary, "changes": changes, "evidence": evidence, "dropped": d1 + d2 + d3,
            "range": range_json(&per.range), "title": data["metric"]["name"], "by": field_name(&objects, &p.opts.by) }),
        )
    }

    // ---------- questions ----------

    fn ask(&self, question: &str) -> Result<Value, String> {
        let question = clip(question, 500);
        if question.is_empty() {
            return Err("error.need_question".into());
        }
        let (metrics, objects) = self.catalog()?;
        let msgs = self.messages();
        let none = |reason: &str| json!({ "ok": false, "reason": reason, "question": question, "answer": msgs.t("ask.no_metric", &[]) });
        if metrics.is_empty() {
            return Ok(none("no_metrics"));
        }
        let list: Vec<Value> = metrics
            .iter()
            .map(|m| {
                let o = objects.iter().find(|o| o["id"] == m["object"]).cloned().unwrap_or(Value::Null);
                json!({ "name": m["name"], "unit": m["unit"], "kind": m["kind"], "object": m["object_name"], "description": m["description"],
                    "split_by": layout::split_fields(&o).into_iter().map(|f| f.1).collect::<Vec<_>>() })
            })
            .collect();
        let mut names: Vec<Value> = metrics.iter().map(|m| m["name"].clone()).collect();
        names.push(json!(""));
        let schema = json!({
            "type": "object",
            "properties": {
                "metric": { "type": "string", "enum": names },
                "from": { "type": "string", "description": "YYYY-MM-DD" },
                "to": { "type": "string", "description": "YYYY-MM-DD, inclusive" },
                "grain": { "type": "string", "enum": GRAINS },
                "by": { "type": "string", "description": "One of the metric's split_by names, or empty" }
            },
            "required": ["metric", "from", "to", "grain", "by"], "additionalProperties": false
        });
        let system = "Pick the one metric from the list that answers the question, the date range it asks about and how to split it. \
            Today is given. Weeks start on Monday. When nothing in the list answers the question, return an empty metric. \
            Do not answer the question yourself.";
        let input = json!({ "question": question, "today": period::ymd(today()), "metrics": list });
        let pick = self
            .host
            .model_json(&self.model(), system, &input, &schema, 60)?;
        let Some(m) = pick["metric"]
            .as_str()
            .filter(|x| !x.is_empty())
            .and_then(|k| find_metric(&metrics, k))
        else {
            return Ok(none("no_match"));
        };
        let grain = pick["grain"]
            .as_str()
            .filter(|g| GRAINS.contains(g))
            .unwrap_or("day")
            .to_string();
        let r = period::resolve(
            "custom",
            pick["from"].as_str().unwrap_or_default(),
            pick["to"].as_str().unwrap_or_default(),
            &grain,
            today(),
        );
        let object = objects
            .iter()
            .find(|o| o["id"] == m["object"])
            .cloned()
            .unwrap_or(Value::Null);
        let by = pick["by"].as_str().unwrap_or_default();
        let by = layout::split_fields(&object)
            .into_iter()
            .find(|f| f.0 == by || f.1 == by)
            .map(|f| f.0)
            .unwrap_or_default();
        let chart = calc::trend(self, m, &r, &grain, &by, None)?;
        let prev = calc::query(self, m, &r.previous(), &grain, None, &[])
            .ok()
            .and_then(|q| num(&q["total"]));
        let top = if by.is_empty() {
            None
        } else {
            calc::group_totals(self, m, &r, &by, &[], 3)
                .ok()
                .and_then(|g| g.into_iter().next())
        };
        let answer = answer_text(
            &msgs,
            &self.lang(),
            m,
            &r,
            num(&chart["total"]),
            prev,
            top.as_ref()
                .map(|t| (field_name(&objects, &by), t.0.clone(), t.1)),
        );
        Ok(
            json!({ "ok": true, "question": question, "metric": calc_meta(m), "from": r.start_ymd(), "to": r.end_ymd(), "grain": grain,
            "by": by, "by_name": field_name(&objects, &by), "chart": chart, "answer": answer }),
        )
    }

    // ---------- records ----------

    /// Fields of one object as the screen lists them: `{ field, name, kind }`, key and time first.
    fn fields(&self, object: &str) -> Result<Value, String> {
        let (_, objects) = self.catalog()?;
        let o = objects
            .iter()
            .find(|o| o["id"] == object || o["name"] == object)
            .ok_or("data.error.no_object")?;
        Ok(
            json!({ "object": o["id"], "name": o["name"], "key": o["key"], "time": o["time"], "fields": object_fields(o) }),
        )
    }

    fn average(&self, object: &Value, field: &str) -> Result<Option<f64>, String> {
        let def = json!({ "name": "avg", "calc": "aggregate", "object": object["id"], "agg": "avg", "field": field, "grain": "month", "filters": [] });
        let q = Dl::call(
            self,
            "query",
            json!({ "definition": def, "from": "2000-01-01", "to": period::ymd(today()), "grain": "month" }),
        );
        if let Ok(q) = q {
            return Ok(num(&q["total"]));
        }
        let r = Dl::call(
            self,
            "records",
            json!({ "object": object["id"], "columns": [field], "limit": 1000 }),
        )?;
        let vals: Vec<f64> = r["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                num(&x[field]).or_else(|| x[field].as_str().and_then(|s| s.parse().ok()))
            })
            .collect();
        Ok((!vals.is_empty()).then(|| vals.iter().sum::<f64>() / vals.len() as f64))
    }

    fn object(&self, key: &str) -> Result<Value, String> {
        let (_, objects) = self.catalog()?;
        objects
            .into_iter()
            .find(|o| o["id"] == key || o["name"] == key)
            .ok_or_else(|| "data.error.no_object".to_string())
    }

    fn resolved_groups(&self, object: &Value, a: &Value) -> Result<Vec<Vec<Value>>, String> {
        let t = today();
        let avg = |f: &str| self.average(object, f);
        let mut out = Vec::new();
        for g in a["groups"].as_array().into_iter().flatten() {
            let conds = g.as_array().cloned().unwrap_or_default();
            if !conds.is_empty() {
                out.push(filters::resolve_group(&conds, t, &avg)?);
            }
        }
        Ok(out)
    }

    /// Records matching any of the groups. One group is one read; several are read up to 1000 rows each
    /// and merged by key (`capped` when a group had more).
    fn records(&self, a: &Value) -> Result<Value, String> {
        let object = self.object(&s(a, "object"))?;
        let groups = self.resolved_groups(&object, a)?;
        let limit = a["limit"].as_u64().unwrap_or(50).clamp(1, 500);
        let offset = a["offset"].as_u64().unwrap_or(0);
        let mut args = json!({ "object": object["id"], "limit": limit, "offset": offset });
        for k in ["q", "columns", "sort"] {
            if !a[k].is_null() && a[k] != "" {
                args[k] = a[k].clone();
            }
        }
        if groups.len() <= 1 {
            if let Some(g) = groups.first() {
                args["filters"] = json!(g);
            }
            let mut r = Dl::call(self, "records", args)?;
            r["capped"] = json!(false);
            return Ok(r);
        }
        let (rows, key, columns, capped) = self.union_rows(&object, &groups, a)?;
        let total = rows.len();
        let page: Vec<Value> = rows
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .collect();
        Ok(
            json!({ "object": object["id"], "key": key, "columns": columns, "rows": page, "total": total, "capped": capped }),
        )
    }

    fn union_rows(
        &self,
        object: &Value,
        groups: &[Vec<Value>],
        a: &Value,
    ) -> Result<(Vec<Value>, String, Value, bool), String> {
        let key = object["key"].as_str().unwrap_or_default().to_string();
        let mut columns = a["columns"].clone();
        if let Some(c) = columns.as_array_mut()
            && !key.is_empty()
            && !c.iter().any(|x| x == key.as_str())
        {
            c.insert(0, json!(key));
        }
        let mut lists = Vec::new();
        let mut capped = false;
        let mut cols = Value::Null;
        for g in groups {
            let mut args =
                json!({ "object": object["id"], "filters": g, "limit": 1000, "offset": 0 });
            if !columns.is_null() {
                args["columns"] = columns.clone();
            }
            if !a["q"].is_null() && a["q"] != "" {
                args["q"] = a["q"].clone();
            }
            if !a["sort"].is_null() {
                args["sort"] = a["sort"].clone();
            }
            let r = Dl::call(self, "records", args)?;
            capped |= r["total"].as_u64().unwrap_or(0) > 1000;
            cols = r["columns"].clone();
            lists.push(r["rows"].as_array().cloned().unwrap_or_default());
        }
        let mut rows = filters::merge(lists, &key);
        if let Some(f) = a["sort"]["field"].as_str() {
            filters::sort_rows(&mut rows, f, a["sort"]["dir"] == "desc");
        }
        Ok((rows, key, cols, capped))
    }

    /// Counts of the matching records by one field and by day (from up to 1000 records; `sample` when there are more).
    fn record_stats(&self, a: &Value) -> Result<Value, String> {
        let object = self.object(&s(a, "object"))?;
        let groups = self.resolved_groups(&object, a)?;
        let time = object["time"].as_str().unwrap_or_default().to_string();
        let filtered: Vec<String> = groups
            .iter()
            .flatten()
            .filter(|f| matches!(f["op"].as_str(), Some("eq" | "in")))
            .filter_map(|f| f["field"].as_str().map(String::from))
            .collect();
        let by = Some(s(a, "by"))
            .filter(|b| !b.is_empty())
            .or_else(|| {
                layout::split_fields(&object)
                    .into_iter()
                    .map(|f| f.0)
                    .find(|f| !filtered.contains(f))
            })
            .unwrap_or_default();
        let mut cols = vec![];
        if !by.is_empty() {
            cols.push(by.clone());
        }
        if !time.is_empty() {
            cols.push(time.clone());
        }
        if cols.is_empty() {
            return Ok(json!({ "by": "", "items": [], "days": [], "total": 0, "sample": false }));
        }
        let args =
            json!({ "object": object["id"], "groups": a["groups"], "q": a["q"], "columns": cols });
        let (rows, total) = if groups.len() <= 1 {
            let mut r = json!({ "object": object["id"], "columns": cols, "limit": 1000 });
            if let Some(g) = groups.first() {
                r["filters"] = json!(g);
            }
            if a["q"].as_str().is_some_and(|q| !q.is_empty()) {
                r["q"] = a["q"].clone();
            }
            let r = Dl::call(self, "records", r)?;
            (
                r["rows"].as_array().cloned().unwrap_or_default(),
                r["total"].as_u64().unwrap_or(0) as usize,
            )
        } else {
            let (rows, ..) = self.union_rows(&object, &groups, &args)?;
            let n = rows.len();
            (rows, n)
        };
        let mut items = filters::count_by(&rows, &by, false);
        let other: i64 = items.iter().skip(5).map(|x| x.1).sum();
        items.truncate(5);
        let days = if time.is_empty() {
            vec![]
        } else {
            filters::count_by(&rows, &time, true)
        };
        Ok(json!({
            "by": by, "by_name": field_name(std::slice::from_ref(&object), &by), "total": total, "sample": total > rows.len(),
            "items": items.into_iter().map(|(v, c)| json!({ "value": v, "count": c })).collect::<Vec<_>>(), "other": other,
            "days": days.into_iter().map(|(t, c)| json!({ "t": t, "count": c })).collect::<Vec<_>>(),
        }))
    }

    /// A sentence to condition groups. The model only picks fields, operators and values; the plugin checks them.
    fn nl_filter(&self, a: &Value) -> Result<Value, String> {
        let text = clip(&s(a, "text"), 500);
        if text.is_empty() {
            return Err("error.need_question".into());
        }
        let object = self.object(&s(a, "object"))?;
        let fields = object_fields(&object);
        let mut described = Vec::new();
        for f in fields.as_array().into_iter().flatten().take(40) {
            let mut d = json!({ "name": f["name"], "kind": f["kind"] });
            if f["kind"] == "category"
                && let Ok(v) = Dl::call(
                    self,
                    "distinct",
                    json!({ "object": object["id"], "field": f["field"], "limit": 20 }),
                )
            {
                d["values"] = json!(
                    v["values"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|x| x["value"].clone())
                        .collect::<Vec<_>>()
                );
            }
            described.push(d);
        }
        let names: Vec<Value> = fields
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| f["name"].clone())
            .collect();
        let ops: Vec<&str> = filters::PLAIN_OPS
            .iter()
            .chain(filters::DATE_OPS.iter())
            .chain(filters::AVG_OPS.iter())
            .copied()
            .collect();
        let schema = json!({
            "type": "object",
            "properties": { "groups": { "type": "array", "maxItems": 4, "items": { "type": "object", "properties": {
                "conditions": { "type": "array", "maxItems": 8, "items": { "type": "object", "properties": {
                    "field": { "type": "string", "enum": names }, "op": { "type": "string", "enum": ops },
                    "values": { "type": "array", "items": { "type": "string" } }, "n": { "type": "number" } },
                    "required": ["field", "op", "values"], "additionalProperties": false } } },
                "required": ["conditions"], "additionalProperties": false } } },
            "required": ["groups"], "additionalProperties": false
        });
        let system = "Turn the sentence into record filters. Conditions inside a group all hold (AND); groups are alternatives (OR). \
            Use only the given fields and operators. For category fields use the listed values exactly. Dates: today, this_week, last_week, \
            this_month, last_month need no values; last_n_days uses n; between uses two YYYY-MM-DD values. avg_gt and avg_lt compare a \
            number field with n times its average. Never write SQL.";
        let input = json!({ "sentence": text, "today": period::ymd(today()), "fields": described });
        let out = self
            .host
            .model_json(&self.model(), system, &input, &schema, 60)?;
        let pairs: Vec<(String, String)> = fields
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                (
                    f["field"].as_str().unwrap_or_default().to_string(),
                    f["name"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let (groups, dropped) = filters::clean_groups(&out["groups"], &pairs);
        Ok(json!({ "groups": groups, "dropped": dropped, "text": text }))
    }

    fn views(&self) -> Result<Value, String> {
        let views: Vec<Value> = self.store().list(Docs::Views);
        let counted: Vec<Value> = thread::scope(|sc| {
            let jobs: Vec<_> = views
                .iter()
                .map(|v| {
                    sc.spawn(move || {
                        let args = json!({ "object": v["object"], "groups": v["groups"], "q": v["q"], "limit": 1 });
                        let mut v = v.clone();
                        v["count"] = self.records(&args).map(|r| r["total"].clone()).unwrap_or(Value::Null);
                        v
                    })
                })
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        Ok(json!({ "views": counted }))
    }

    fn save_view(&self, a: &Value) -> Rpc {
        let v = &a["view"];
        let name = clip(v["name"].as_str().unwrap_or_default(), 60);
        if name.is_empty() {
            return Err(user("error.need_name"));
        }
        let id = v["id"]
            .as_str()
            .filter(|x| x.len() == 16)
            .map(String::from)
            .unwrap_or_else(new_id);
        let doc = json!({ "id": id, "name": name, "object": v["object"], "groups": v["groups"], "columns": v["columns"], "sort": v["sort"],
            "q": v["q"], "updated_at": now() });
        self.store()
            .put(Docs::Views, &id, &doc)
            .map_err(|e| (-32603, e))?;
        Ok(json!({ "view": doc }))
    }

    // ---------- analysis ----------

    fn analyze(&self, a: &Value) -> Result<Value, String> {
        let per = period_of(a, today());
        let (metrics, objects) = self.catalog()?;
        let m = find_metric(&metrics, &s(a, "metric")).ok_or("data.error.no_metric")?;
        let object = objects
            .iter()
            .find(|o| o["id"] == m["object"])
            .cloned()
            .unwrap_or(Value::Null);
        let r = per.range;
        let kpi = calc::kpi(self, m, &r, per.cmp.as_ref(), &per.grain)?;
        // The chart shows the comparison period and then the current one, with the current one shaded.
        let cur = calc::query(self, m, &r, &per.grain, None, &[])?;
        let prev_q = match per.cmp.as_ref() {
            Some(c) if per.compare == "previous" => {
                Some(calc::query(self, m, c, &per.grain, None, &[])?)
            }
            _ => None,
        };
        let pts = |q: &Value| -> Vec<Value> { q["series"].as_array().cloned().unwrap_or_default() };
        let mut labels = Vec::new();
        let mut values = Vec::new();
        if let Some(q) = &prev_q {
            for p in pts(q) {
                labels.push(p["t"].clone());
                values.push(p["value"].clone());
            }
        }
        let band = labels.len();
        for p in pts(&cur) {
            labels.push(p["t"].clone());
            values.push(p["value"].clone());
        }
        let extra = if m["calc"] == "derived" && m["derived"]["op"] == "ratio" {
            find_metric(&metrics, m["derived"]["a"].as_str().unwrap_or_default()).and_then(|x| {
                calc::query(self, x, &r, &per.grain, None, &[])
                    .ok()
                    .map(|q| json!({ "metric": calc_meta(x), "value": q["total"] }))
            })
        } else {
            None
        };
        let props: Vec<(String, String)> =
            layout::split_fields(&object).into_iter().take(8).collect();
        let mut rows = Vec::new();
        if let Some(c) = per.cmp.as_ref() {
            let parts: Vec<Vec<calc::Contribution>> = thread::scope(|sc| {
                let ms = &metrics;
                let jobs: Vec<_> = props
                    .iter()
                    .map(|(f, _)| {
                        sc.spawn(move || {
                            calc::contributions_for(self, m, ms, &r, c, f).unwrap_or_default()
                        })
                    })
                    .collect();
                jobs.into_iter().filter_map(|j| j.join().ok()).collect()
            });
            let change = num(&kpi["value"]).unwrap_or(0.0) - num(&kpi["prev"]).unwrap_or(0.0);
            rows = calc::rank(parts.into_iter().flatten().collect(), change, 10)
                .into_iter()
                .map(|c| {
                    let name = props.iter().find(|p| p.0 == c.prop).map(|p| p.1.clone()).unwrap_or_default();
                    json!({ "prop": c.prop, "prop_name": name, "value": c.value, "contrib": c.contrib, "cur": c.cur, "prev": c.prev })
                })
                .collect();
        }
        let drill = rows.first().and_then(|top| {
            let p = top["prop"].as_str()?;
            let v = top["value"].as_str()?;
            self.drill_rows(m, &r, &props, p, v).ok()
        });
        Ok(json!({
            "metric": calc_meta(m), "kpi": kpi, "range": range_json(&r), "cmp": per.cmp.as_ref().map(range_json), "compare": per.compare,
            "chart": { "labels": labels, "values": values, "band": band, "target": kpi["target"] },
            "extra": extra, "contributions": rows, "drill": drill, "props": props.iter().map(|p| json!({ "field": p.0, "name": p.1 })).collect::<Vec<_>>(),
            "object": object["id"], "object_name": object["name"], "time": object["time"], "filters": m["filters"],
        }))
    }

    fn drill_rows(
        &self,
        m: &Value,
        r: &Range,
        props: &[(String, String)],
        prop: &str,
        value: &str,
    ) -> Result<Value, String> {
        let by = props
            .iter()
            .find(|p| p.0 != prop)
            .ok_or("error.no_property")?;
        let f = vec![json!({ "field": prop, "op": "eq", "values": [value] })];
        let items = calc::group_totals(self, m, r, &by.0, &f, 5)?;
        Ok(
            json!({ "prop": prop, "value": value, "by": by.0, "by_name": by.1,
            "items": items.into_iter().take(5).map(|(k, v)| json!({ "label": k, "value": v })).collect::<Vec<_>>() }),
        )
    }

    fn drill(&self, a: &Value) -> Result<Value, String> {
        let per = period_of(a, today());
        let (metrics, objects) = self.catalog()?;
        let m = find_metric(&metrics, &s(a, "metric")).ok_or("data.error.no_metric")?;
        let object = objects
            .iter()
            .find(|o| o["id"] == m["object"])
            .cloned()
            .unwrap_or(Value::Null);
        let props: Vec<(String, String)> = layout::split_fields(&object);
        self.drill_rows(m, &per.range, &props, &s(a, "prop"), &s(a, "value"))
    }

    fn analysis_summary(&self, a: &Value) -> Result<Value, String> {
        let data = self.analyze(a)?;
        let input = json!({ "metric": data["metric"], "current": data["kpi"]["value"], "previous": data["kpi"]["prev"], "change": data["kpi"]["delta"],
            "change_kind": data["kpi"]["delta_kind"], "target": data["kpi"]["target"], "period": data["range"], "compare_period": data["cmp"],
            "series": data["chart"], "contributions": data["contributions"], "inside_top": data["drill"] });
        let schema = json!({ "type": "object", "properties": { "lines": { "type": "array", "items": { "type": "string" }, "maxItems": 3 } },
            "required": ["lines"], "additionalProperties": false });
        let system = format!(
            "Write three short lines about why this metric changed, in {}. Use only numbers from the input, written the same way or rounded. \
             Lead with the change, then the values that contributed most. No advice, no markdown.",
            lang_name(&self.lang())
        );
        let out = self
            .host
            .model_json(&self.model(), &system, &input, &schema, 90)?;
        let mut allowed = Vec::new();
        calc::numbers_in(&input, &mut allowed);
        let lines: Vec<String> = out["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(|t| clip(t, 300)))
            .filter(|t| !t.is_empty() && calc::grounded(t, &allowed))
            .collect();
        if lines.is_empty() {
            return Err("error.explain_empty".into());
        }
        Ok(json!({ "lines": lines }))
    }

    // ---------- Today ----------

    fn today_cards(&self) -> Result<Value, String> {
        let (metrics, _) = self.catalog()?;
        let mut keys = self.store().pins();
        if keys.is_empty() {
            keys = self
                .dashboards()
                .first()
                .map(|d| {
                    d.panels
                        .iter()
                        .filter(|p| p.kind == "kpi")
                        .take(4)
                        .map(|p| p.metric.clone())
                        .collect()
                })
                .unwrap_or_default();
        }
        let per = period_of(
            &json!({ "grain": "day", "preset": "last7", "compare": "previous" }),
            today(),
        );
        let cards: Vec<Value> = thread::scope(|sc| {
            let jobs: Vec<_> = keys
                .iter()
                .filter_map(|k| find_metric(&metrics, k))
                .map(|m| {
                    let per = &per;
                    sc.spawn(move || {
                        calc::kpi(self, m, &per.range, per.cmp.as_ref(), &per.grain).unwrap_or_else(
                            |e| json!({ "kind": "kpi", "metric": calc_meta(m), "error": e }),
                        )
                    })
                })
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        Ok(
            json!({ "cards": cards, "range": range_json(&per.range), "pinned": !self.store().pins().is_empty() }),
        )
    }

    // ---------- exports ----------

    fn export_path(&self, name: &str, ext: &str) -> PathBuf {
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        self.env()
            .data
            .join("exports")
            .join(format!("{}-{stamp}.{ext}", safe_name(name)))
    }

    fn panel_rows(&self, p: &Panel, data: &Value, objects: &[Value]) -> Vec<Vec<String>> {
        let msgs = self.messages();
        let lang = self.lang();
        let unit = data["metric"]["unit"].as_str().unwrap_or_default();
        let name = data["metric"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let n = |v: &Value| num(v).map(|x| x.to_string()).unwrap_or_default();
        match data["kind"].as_str() {
            Some("trend") => {
                let mut head = vec![msgs.t("csv.time", &[])];
                let series = data["series"].as_array().cloned().unwrap_or_default();
                head.extend(series.iter().map(|s| {
                    s["name"]
                        .as_str()
                        .filter(|x| !x.is_empty())
                        .map(String::from)
                        .unwrap_or_else(|| name.clone())
                }));
                let mut rows = vec![head];
                for (i, l) in data["labels"].as_array().into_iter().flatten().enumerate() {
                    let mut r = vec![l.as_str().unwrap_or_default().to_string()];
                    r.extend(series.iter().map(|s| n(&s["values"][i])));
                    rows.push(r);
                }
                rows
            }
            Some("breakdown") => {
                let mut rows = vec![vec![
                    field_name(objects, data["prop"].as_str().unwrap_or_default()),
                    name,
                ]];
                for it in data["items"].as_array().into_iter().flatten() {
                    rows.push(vec![
                        it["label"].as_str().unwrap_or_default().to_string(),
                        n(&it["value"]),
                    ]);
                }
                if !data["other"].is_null() {
                    rows.push(vec![msgs.t("ui.other", &[]), n(&data["other"])]);
                }
                rows
            }
            Some("table") => {
                let mut head = vec![
                    field_name(objects, data["prop"].as_str().unwrap_or_default()),
                    name,
                    msgs.t("csv.change", &[]),
                ];
                head.extend(
                    data["columns"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| c["metric"]["name"].as_str().unwrap_or_default().to_string()),
                );
                let mut rows = vec![head];
                for r in data["rows"].as_array().into_iter().flatten() {
                    let mut x = vec![
                        r["label"].as_str().unwrap_or_default().to_string(),
                        n(&r["value"]),
                        n(&r["change"]),
                    ];
                    x.extend(r["cells"].as_array().into_iter().flatten().map(n));
                    rows.push(x);
                }
                rows
            }
            _ => {
                let _ = p;
                vec![
                    vec![
                        msgs.t("csv.metric", &[]),
                        msgs.t("csv.from", &[]),
                        msgs.t("csv.to", &[]),
                        msgs.t("csv.value", &[]),
                        msgs.t("csv.prev", &[]),
                        msgs.t("csv.change", &[]),
                        msgs.t("csv.target", &[]),
                        msgs.t("csv.unit", &[]),
                    ],
                    vec![
                        name,
                        s(data, "from"),
                        s(data, "to"),
                        n(&data["value"]),
                        n(&data["prev"]),
                        num(&data["delta"])
                            .map(|d| {
                                delta_text(d, data["delta_kind"].as_str().unwrap_or("pct"), &lang)
                            })
                            .unwrap_or_default(),
                        n(&data["target"]),
                        unit.to_string(),
                    ],
                ]
            }
        }
    }

    fn export_panel_csv(&self, a: &Value) -> Result<Value, String> {
        let per = period_of(a, today());
        let p: Panel = serde_json::from_value(a["panel"].clone())
            .map_err(|_| "error.bad_dashboard".to_string())?;
        let (metrics, objects) = self.catalog()?;
        let data = self.panel_data(&p, &metrics, &objects, &per)?;
        let name = format!(
            "{} {}-{}",
            data["metric"]["name"].as_str().unwrap_or("panel"),
            per.range.start_ymd(),
            per.range.end_ymd()
        );
        let id = new_id();
        let store = self.store();
        store.export_start(&id, &clip(&name, 80), "csv")?;
        let path = self.export_path(&name, "csv");
        let text = csv(&self.panel_rows(&p, &data, &objects));
        match write_atomic(&path, text.as_bytes()) {
            Ok(()) => store.export_finish(&id, Ok(&path)),
            Err(e) => {
                store.export_finish(&id, Err(&e));
                return Err("error.write".into());
            }
        }
        Ok(json!({ "export": store.exports(10).into_iter().find(|e| e["id"] == id.as_str()) }))
    }

    /// Every panel as one CSV in a ZIP, in the background. Progress is in `exports`.
    fn export_dashboard_csv(self: &Arc<Self>, a: &Value) -> Rpc {
        let d: Dashboard = self
            .store()
            .get(Docs::Dashboards, &s(a, "id"))
            .ok_or_else(|| user("error.not_found"))?;
        let id = new_id();
        let per = period_of(a, today());
        let name = format!(
            "{} {}-{}",
            d.name,
            per.range.start_ymd(),
            per.range.end_ymd()
        );
        self.store()
            .export_start(&id, &clip(&name, 80), "zip")
            .map_err(|e| (-32603, e))?;
        let app = self.clone();
        let eid = id.clone();
        thread::spawn(move || {
            let store = app.store();
            let result = (|| -> Result<PathBuf, String> {
                let (metrics, objects) = app.catalog()?;
                let mut entries = Vec::new();
                let total = d.panels.len().max(1);
                for (i, p) in d.panels.iter().enumerate() {
                    let data = app.panel_data(p, &metrics, &objects, &per)?;
                    let title = data["metric"]["name"].as_str().unwrap_or("panel");
                    let file = format!(
                        "{:02} {}.csv",
                        i + 1,
                        safe_name(&format!(
                            "{title} {}",
                            app.messages().t(&format!("kind.{}", p.kind), &[])
                        ))
                    );
                    entries.push((file, csv(&app.panel_rows(p, &data, &objects)).into_bytes()));
                    store.export_progress(&eid, ((i + 1) * 95 / total) as i64);
                }
                let path = app.export_path(&name, "zip");
                write_atomic(&path, &zip(&entries))?;
                Ok(path)
            })();
            match result {
                Ok(p) => store.export_finish(&eid, Ok(&p)),
                Err(e) => store.export_finish(&eid, Err(&e)),
            }
            app.host
                .notice("notice.export_done", json!({ "name": name }), "info");
        });
        Ok(
            json!({ "export": self.store().exports(10).into_iter().find(|e| e["id"] == id.as_str()) }),
        )
    }

    /// All matching records as CSV (up to 50,000), in the background.
    fn export_records_csv(self: &Arc<Self>, a: &Value) -> Rpc {
        let id = new_id();
        let name = clip(
            &Some(s(a, "name"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| s(a, "object")),
            60,
        );
        self.store()
            .export_start(&id, &name, "csv")
            .map_err(|e| (-32603, e))?;
        let app = self.clone();
        let a = a.clone();
        let eid = id.clone();
        thread::spawn(move || {
            let store = app.store();
            let result = (|| -> Result<PathBuf, String> {
                let mut rows: Vec<Value> = Vec::new();
                let mut columns;
                let mut offset = 0u64;
                loop {
                    let mut args = a.clone();
                    args["limit"] = json!(500);
                    args["offset"] = json!(offset);
                    let r = app.records(&args)?;
                    columns = r["columns"].clone();
                    let page = r["rows"].as_array().cloned().unwrap_or_default();
                    let total = r["total"].as_u64().unwrap_or(0).min(50_000);
                    offset += page.len() as u64;
                    rows.extend(page.clone());
                    store.export_progress(&eid, ((offset * 95) / total.max(1)).min(95) as i64);
                    if page.is_empty() || offset >= total {
                        break;
                    }
                }
                let (_, objects) = app.catalog()?;
                let cols: Vec<String> = columns
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.as_str().map(String::from))
                    .collect();
                let mut out = vec![
                    cols.iter()
                        .map(|c| field_name(&objects, c))
                        .collect::<Vec<_>>(),
                ];
                for r in rows {
                    out.push(
                        cols.iter()
                            .map(|c| match &r[c] {
                                Value::Null => String::new(),
                                Value::String(s) => s.clone(),
                                v => v.to_string(),
                            })
                            .collect(),
                    );
                }
                let path = app.export_path(&name, "csv");
                write_atomic(&path, csv(&out).as_bytes())?;
                Ok(path)
            })();
            match result {
                Ok(p) => store.export_finish(&eid, Ok(&p)),
                Err(e) => store.export_finish(&eid, Err(&e)),
            }
            app.host
                .notice("notice.export_done", json!({ "name": name }), "info");
        });
        Ok(
            json!({ "export": self.store().exports(10).into_iter().find(|e| e["id"] == id.as_str()) }),
        )
    }

    /// A PNG the screen drew from its SVG (`data` is base64, with or without the `data:` prefix).
    fn save_png(&self, a: &Value) -> Rpc {
        let raw = s(a, "data");
        let b64 = raw.split_once(',').map(|x| x.1).unwrap_or(&raw);
        let bytes = base64_decode(b64)
            .filter(|b| b.starts_with(&[0x89, b'P', b'N', b'G']))
            .ok_or_else(|| user("error.bad_image"))?;
        if bytes.len() > 40 * 1024 * 1024 {
            return Err(user("error.bad_image"));
        }
        let name = clip(&s(a, "name"), 80);
        let id = new_id();
        let store = self.store();
        store
            .export_start(&id, &name, "png")
            .map_err(|e| (-32603, e))?;
        let path = self.export_path(&name, "png");
        match write_atomic(&path, &bytes) {
            Ok(()) => store.export_finish(&id, Ok(&path)),
            Err(e) => {
                store.export_finish(&id, Err(&e));
                return Err(user("error.write"));
            }
        }
        Ok(json!({ "export": store.exports(10).into_iter().find(|e| e["id"] == id.as_str()) }))
    }
}

fn calc_meta(m: &Value) -> Value {
    json!({ "id": m["id"], "name": m["name"], "unit": m["unit"], "good_direction": m["good_direction"], "kind": m["kind"], "target": m["target"], "object": m["object"] })
}

fn first_split(m: &Value, objects: &[Value]) -> Option<String> {
    m["by"][0].as_str().map(String::from).or_else(|| {
        let o = objects.iter().find(|o| o["id"] == m["object"])?;
        layout::split_fields(o).into_iter().next().map(|f| f.0)
    })
}

/// The name people see for a field (`ai:<id>` becomes the AI property name).
pub fn field_name(objects: &[Value], field: &str) -> String {
    if field.is_empty() {
        return String::new();
    }
    for o in objects {
        if let Some(id) = field.strip_prefix("ai:")
            && let Some(a) = o["ai_properties"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["id"] == id)
        {
            return a["name"].as_str().unwrap_or(field).to_string();
        }
        if let Some(p) = o["properties"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["column"] == field)
        {
            return p["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .unwrap_or(field)
                .to_string();
        }
    }
    field.to_string()
}

/// `{ field, name, kind, group }` for every column and AI property of an object.
pub fn object_fields(o: &Value) -> Value {
    let mut out: Vec<Value> = o["properties"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| json!({ "field": p["column"], "name": p["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(p["column"].as_str().unwrap_or_default()), "kind": p["kind"], "group": p["group"] }))
        .collect();
    for (col, kind) in [(&o["key"], "text"), (&o["time"], "date")] {
        if let Some(c) = col.as_str()
            && !out.iter().any(|f| f["field"] == c)
        {
            out.insert(
                0,
                json!({ "field": c, "name": c, "kind": kind, "group": "" }),
            );
        }
    }
    for a in o["ai_properties"].as_array().into_iter().flatten() {
        let kind = if matches!(a["kind"].as_str(), Some("classify" | "sentiment" | "yesno")) {
            "category"
        } else {
            "text"
        };
        out.push(json!({ "field": format!("ai:{}", a["id"].as_str().unwrap_or_default()), "name": a["name"], "kind": kind, "group": a["group"], "ai": a["kind"] }));
    }
    json!(out)
}

/// The chart without ids, for the model.
fn strip_meta(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(m) = v.get_mut("metric").and_then(Value::as_object_mut) {
        m.remove("id");
        m.remove("object");
    }
    v
}

/// Numbers the model may quote, worked out here so it does not compute them: per series first, last, max, min, total
/// and change; shares of a breakdown.
pub fn facts(d: &Value) -> Value {
    let mut out = Vec::new();
    match d["kind"].as_str() {
        Some("trend") => {
            let labels: Vec<&str> = d["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let mut all_total = 0.0;
            let mut per = Vec::new();
            for s in d["series"].as_array().into_iter().flatten() {
                let vals: Vec<(usize, f64)> = s["values"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(i, v)| num(v).map(|x| (i, x)))
                    .collect();
                let Some(first) = vals.first() else { continue };
                let last = vals.last().expect("non-empty");
                let max = vals
                    .iter()
                    .copied()
                    .fold(*first, |a, b| if b.1 > a.1 { b } else { a });
                let min = vals
                    .iter()
                    .copied()
                    .fold(*first, |a, b| if b.1 < a.1 { b } else { a });
                let total: f64 = vals.iter().map(|x| x.1).sum();
                all_total += total;
                per.push((s["name"].clone(), total));
                out.push(json!({ "series": s["name"], "first": first.1, "first_at": labels.get(first.0), "last": last.1, "last_at": labels.get(last.0),
                    "max": max.1, "max_at": labels.get(max.0), "min": min.1, "min_at": labels.get(min.0), "sum_of_points": total,
                    "change_first_to_last_pct": if first.1 != 0.0 { json!(round2((last.1 - first.1) / first.1.abs() * 100.0)) } else { Value::Null } }));
            }
            if all_total > 0.0 && per.len() > 1 {
                for (n, t) in per {
                    out.push(json!({ "series": n, "share_of_points_pct": round2(t / all_total * 100.0) }));
                }
            }
        }
        Some("breakdown") => {
            let items = d["items"].as_array().cloned().unwrap_or_default();
            let total: f64 = items.iter().filter_map(|i| num(&i["value"])).sum::<f64>()
                + num(&d["other"]).unwrap_or(0.0);
            if total > 0.0 && calc::additive(&d["metric"]) {
                for i in items {
                    out.push(json!({ "label": i["label"], "share_pct": num(&i["value"]).map(|v| round2(v / total * 100.0)) }));
                }
            }
        }
        _ => {
            if let (Some(c), Some(p)) = (num(&d["value"]), num(&d["prev"])) {
                out.push(json!({ "difference": round2(c - p) }));
            }
        }
    }
    json!(out)
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

pub fn lang_name(lang: &str) -> &'static str {
    match lang {
        "ko" => "Korean (plain, polite 해요체)",
        "ja" => "Japanese",
        "zh-Hans" => "Simplified Chinese",
        "es" => "Spanish",
        "fr" => "French",
        "pt-BR" => "Brazilian Portuguese",
        _ => "English",
    }
}

/// The one-line answer, written from the numbers (the model never writes it).
pub fn answer_text(
    msgs: &Messages,
    lang: &str,
    m: &Value,
    r: &Range,
    total: Option<f64>,
    prev: Option<f64>,
    top: Option<(String, String, Option<f64>)>,
) -> String {
    let unit = m["unit"].as_str().unwrap_or_default();
    let value = total
        .map(|v| format_value(v, unit, lang))
        .unwrap_or_else(|| "-".into());
    let range = if r.from == r.to {
        r.start_ymd()
    } else {
        format!("{} ~ {}", r.start_ymd(), r.end_ymd())
    };
    let name = m["name"].as_str().unwrap_or_default();
    let mut text = msgs.t(
        "ask.answer",
        &[("metric", name), ("range", &range), ("value", &value)],
    );
    let (d, kind) = calc::delta(total, prev, unit);
    if let Some(d) = d {
        text.push_str(&msgs.t("ask.answer_delta", &[("delta", &delta_text(d, kind, lang))]));
    }
    if let Some((by, label, v)) = top {
        let v = v
            .map(|x| format_value(x, unit, lang))
            .unwrap_or_else(|| "-".into());
        text.push_str(&msgs.t(
            "ask.answer_top",
            &[("by", &by), ("top", &label), ("value", &v)],
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::period::parse;

    #[test]
    fn periods_from_screen_arguments() {
        let t = parse("2026-12-21").unwrap();
        let p = period_of(
            &json!({ "grain": "day", "preset": "last7", "compare": "previous" }),
            t,
        );
        assert_eq!(
            (p.range.start_ymd(), p.cmp.unwrap().start_ymd()),
            ("2026-12-15".into(), "2026-12-08".into())
        );
        let p = period_of(&json!({ "grain": "minute", "compare": "none" }), t);
        assert_eq!(p.grain, "day");
        assert!(p.cmp.is_none());
        let p = period_of(&json!({ "grain": "hour" }), t);
        assert_eq!((p.range.from, p.compare.as_str()), (t, "previous"));
    }

    #[test]
    fn answers_are_written_from_numbers() {
        let msgs = Messages::from(
            json!({ "ask": { "answer": "{metric} ({range}): {value}", "answer_delta": ", {delta}", "answer_top": ". {by} {top} {value}" } }),
        );
        let m = json!({ "name": "매출", "unit": "원" });
        let r = Range {
            from: parse("2026-12-15").unwrap(),
            to: parse("2026-12-21").unwrap(),
            monthly: false,
        };
        let t = answer_text(
            &msgs,
            "ko",
            &m,
            &r,
            Some(1_285_000_000.0),
            Some(1_250_000_000.0),
            Some(("채널".into(), "채널톡".into(), Some(642_000_000.0))),
        );
        assert_eq!(
            t,
            "매출 (2026-12-15 ~ 2026-12-21): 12.85억원, +2.8%. 채널 채널톡 6.42억원"
        );
    }

    #[test]
    fn fields_and_facts() {
        let o = json!({ "key": "문의ID", "time": "접수 시각", "properties": [{ "column": "채널", "name": "채널", "kind": "category" }],
            "ai_properties": [{ "id": "a1", "name": "VOC 분류", "kind": "classify" }, { "id": "a2", "name": "요약", "kind": "summary" }] });
        let f = object_fields(&o);
        assert_eq!(f[0]["field"], "접수 시각");
        assert_eq!(f[1]["field"], "문의ID");
        assert_eq!(f[3]["kind"], "category");
        assert_eq!(f[4]["kind"], "text");
        assert_eq!(field_name(std::slice::from_ref(&o), "ai:a1"), "VOC 분류");
        let d = json!({ "kind": "trend", "labels": ["12/01", "12/02"], "series": [{ "name": "A", "values": [100, 150] }, { "name": "B", "values": [50, null] }] });
        let x = facts(&d);
        assert_eq!(x[0]["change_first_to_last_pct"], 50.0);
        assert_eq!(x[0]["max_at"], "12/02");
        assert_eq!(x[2]["share_of_points_pct"], 83.33);
    }
}
