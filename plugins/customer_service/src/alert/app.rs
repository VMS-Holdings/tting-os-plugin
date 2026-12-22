use crate::alert::engine::{self, Metrics, Outcome, Summarizer, Writer, Zone};
use crate::alert::model::*;
use crate::alert::store::{AlertQuery, Store};
use crate::link::Link;
use crate::rpc::{NOT_FOUND, Rpc, lock, opt, s, user};
use crate::text::Texts;
use crate::util::signed_pct;
use crate::util::{format_value, new_id, now};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const METHODS: [&str; 15] = [
    "overview",
    "rules",
    "rule",
    "save_rule",
    "delete_rule",
    "run_rule",
    "preview_rule",
    "filter_options",
    "alerts",
    "alert",
    "ack",
    "resend",
    "slack_status",
    "test_slack",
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

pub struct App {
    pub host: Link,
    env: RwLock<Env>,
    texts: RwLock<Texts>,
    secret: Mutex<Option<(Instant, Option<String>)>>,
    ticking: AtomicBool,
}

/// Metric values from the data section.
struct Data<'a>(&'a Link);

impl Metrics for Data<'_> {
    fn query(&self, args: Value) -> Result<Value, String> {
        self.0.call("data", "query", args)
    }
    fn metric(&self, id: &str) -> Result<Value, String> {
        self.0.call("data", "metric", json!({ "id": id }))
    }
}

/// Conversation facts and report lines from the CX section.
struct CxFacts<'a>(&'a Link);

impl crate::alert::cx::Facts for CxFacts<'_> {
    fn facts(&self, args: Value) -> Result<Value, String> {
        self.0.call("cx", "alert_facts", args)
    }
    fn report(&self, args: Value) -> Result<Value, String> {
        self.0.call("cx", "report_lines", args)
    }
}

/// Report lines from the model in the plugin's model setting.
struct ModelSummary<'a> {
    host: &'a Link,
    model: String,
}

impl Summarizer for ModelSummary<'_> {
    fn summarize(&self, rule: &Rule, items: &[Item], lang: &str) -> Option<Vec<String>> {
        let metrics: Vec<Value> = items
            .iter()
            .filter(|i| i.error.is_none())
            .map(|i| {
                json!({
                    "metric": i.name,
                    "value": i.value.map(|v| format_value(v, &i.unit, lang)),
                    "previous": i.prev.map(|v| format_value(v, &i.unit, lang)),
                    "change": i.change_pct.map(signed_pct),
                    "target": i.target.map(|v| format_value(v, &i.unit, lang)),
                    "good_direction": i.good_direction,
                })
            })
            .collect();
        let input = json!({ "report": rule.name, "period": rule.grain, "language": lang, "metrics": metrics });
        let system = "You write a short metric report for a team. Write at most three lines in the language given in `language`. \
Each line names one metric, its value and its change against the previous period, and says when it is past its target or moving the wrong way \
(good_direction up means higher is better). Pick the changes that matter most. Use only the numbers given, copied as written. \
No greetings, no emojis, no markdown, no line numbers.";
        let schema = json!({
            "type": "object",
            "properties": { "lines": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 3 } },
            "required": ["lines"],
            "additionalProperties": false
        });
        let v = self
            .host
            .model_json(&self.model, system, &input, &schema, 60)
            .ok()?;
        let lines: Vec<String> = str_list(&v["lines"])
            .into_iter()
            .map(|l| l.trim().chars().take(300).collect::<String>())
            .filter(|l| !l.is_empty())
            .take(3)
            .collect();
        (!lines.is_empty()).then_some(lines)
    }
}

fn mask_webhook(url: &str) -> String {
    let Some(rest) = url.strip_prefix("https://hooks.slack.com/") else {
        return "******".into();
    };
    let parts: Vec<String> = rest
        .split('/')
        .enumerate()
        .map(|(i, p)| {
            if i == 0 {
                p.to_string()
            } else {
                format!("{}****", p.chars().take(2).collect::<String>())
            }
        })
        .collect();
    format!("https://hooks.slack.com/{}", parts.join("/"))
}

pub fn valid_webhook(url: &str) -> bool {
    url.starts_with("https://hooks.slack.com/")
        && !url.contains(char::is_whitespace)
        && url.len() < 500
}

impl App {
    pub fn new(host: Link) -> Self {
        App {
            host,
            env: RwLock::new(Env::default()),
            texts: RwLock::new(Texts::default()),
            secret: Mutex::new(None),
            ticking: AtomicBool::new(false),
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

    fn webhook(&self) -> Option<String> {
        if let Some((at, v)) = lock(&self.secret).as_ref()
            && at.elapsed() < Duration::from_secs(30)
        {
            return v.clone();
        }
        let v = self.host.secret("slack_webhook");
        *lock(&self.secret) = Some((Instant::now(), v.clone()));
        v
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
        *self.texts.write().unwrap_or_else(|e| e.into_inner()) = Texts::load(&env.dir, "alert");
        Ok(Value::Null)
    }

    pub fn call(self: &Arc<Self>, method: &str, a: &Value) -> Rpc {
        let id = s(a, "id");
        match method {
            "overview" => Ok(self.overview()),
            "rules" => Ok(json!({ "rules": self.store().rules() })),
            "rule" => self
                .store()
                .rule(&id)
                .map(|r| json!(r))
                .ok_or(user("error.not_found")),
            "save_rule" => self.save_rule(if a["rule"].is_object() { &a["rule"] } else { a }),
            "delete_rule" => {
                if !self.store().delete_rule(&id).map_err(|e| (-32603, e))? {
                    return Err(user("error.not_found"));
                }
                Ok(Value::Null)
            }
            "run_rule" => {
                let rule = self.store().rule(&id).ok_or(user("error.not_found"))?;
                Ok(self.run(rule, true, None, Utc::now()))
            }
            "preview_rule" => {
                let mut rule: Rule = serde_json::from_value(if a["rule"].is_object() {
                    a["rule"].clone()
                } else {
                    a.clone()
                })
                .map_err(|_| user("error.bad_rule"))?;
                if rule.name.trim().is_empty() {
                    rule.name = "-".into();
                }
                rule.validate().map_err(user)?;
                let texts = self.texts();
                let lang = self.lang();
                let w = Writer {
                    texts: &texts,
                    lang: &lang,
                };
                let now_utc = Utc::now();
                let zone = Zone::parse(&rule.timezone);
                let facts = CxFacts(&self.host);
                if matches!(rule.kind.as_str(), "angry" | "keyword_spike")
                    || (rule.kind == "report" && rule.metrics.is_empty())
                {
                    let lines = if rule.kind == "report" {
                        crate::alert::cx::report_lines(&rule, &facts, &lang, zone.local(now_utc))
                    } else {
                        struct NoSum;
                        impl Summarizer for NoSum {
                            fn summarize(
                                &self,
                                _: &Rule,
                                _: &[Item],
                                _: &str,
                            ) -> Option<Vec<String>> {
                                None
                            }
                        }
                        let out = crate::alert::cx::evaluate(
                            &rule,
                            &facts,
                            &Data(&self.host),
                            &w,
                            &NoSum,
                            now_utc,
                            "preview",
                        );
                        out.alert.map(|a| a.summary).unwrap_or_default()
                    };
                    return Ok(json!({ "series": [], "bounds": [], "hits": [], "count": 0,
                        "sample": { "lines": lines, "at": w.at_label(zone.local(now_utc)) } }));
                }
                let mut base = rule.clone();
                if base.kind == "combo" {
                    base.kind = "threshold".into();
                }
                let mut v = engine::preview(&base, &Data(&self.host), &w, now_utc).map_err(user)?;
                if rule.kind == "report" {
                    let extra =
                        crate::alert::cx::report_lines(&rule, &facts, &lang, zone.local(now_utc));
                    if let Some(lines) = v["sample"]["lines"].as_array_mut() {
                        lines.extend(extra.into_iter().map(Value::String));
                    }
                }
                Ok(v)
            }
            "filter_options" => self.filter_options(&s(a, "metric")),
            "alerts" => Ok(self.alerts(a)),
            "alert" => self
                .store()
                .alert(&id)
                .map(|x| json!(x))
                .ok_or(user("error.not_found")),
            "ack" => self.ack(a),
            "resend" => self.resend(&id, &s(a, "kind")),
            "slack_status" => Ok(self.slack_status()),
            "test_slack" => {
                *lock(&self.secret) = None;
                let lang = self.lang();
                let text = self.texts().t(&lang, "msg.test", &[]);
                self.post_slack(&json!({ "text": text })).map_err(user)?;
                Ok(json!({ "ok": true }))
            }
            "format_value" => Ok(
                json!({ "text": format_value(a["value"].as_f64().unwrap_or(0.0), &s(a, "unit"), &opt(a, "lang").unwrap_or_else(|| self.lang())) }),
            ),
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    // ---------- overview ----------

    fn overview(&self) -> Value {
        let store = self.store();
        let (metrics, data_error) = match self.host.call("data", "metrics", json!({})) {
            Ok(v) => (v["metrics"].clone(), Value::Null),
            Err(e) => (Value::Null, json!(e)),
        };
        let zone = Zone::Local;
        let now = Utc::now();
        json!({
            "rules": store.rules(),
            "metrics": metrics,
            "data_error": data_error,
            "counts": { "new": store.count(Some("new")), "acked": store.count(Some("acked")), "all": store.count(None) },
            "timezone": { "name": zone.name(), "offset": zone.offset_minutes(now), "label": engine::utc_label(zone.offset_minutes(now)) },
            "slack": self.slack_status(),
            "lang": self.lang(),
        })
    }

    fn slack_status(&self) -> Value {
        match self.webhook() {
            Some(u) => {
                json!({ "set": true, "valid": valid_webhook(&u), "masked": mask_webhook(&u) })
            }
            None => json!({ "set": false, "valid": false, "masked": null }),
        }
    }

    fn filter_options(&self, metric: &str) -> Rpc {
        let m = self
            .host
            .call("data", "metric", json!({ "id": metric }))
            .map_err(user)?;
        let object = m["object"].as_str().unwrap_or_default().to_string();
        let objects = self.host.call("data", "objects", json!({})).map_err(user)?;
        let Some(o) = objects["objects"]
            .as_array()
            .and_then(|a| a.iter().find(|o| o["id"].as_str() == Some(object.as_str())))
            .cloned()
        else {
            return Ok(json!({ "fields": [] }));
        };
        let mut fields = vec![];
        let props = o["properties"].as_array().cloned().unwrap_or_default();
        for p in props.iter().filter(|p| p["kind"] == "category").take(8) {
            let field = p["column"].as_str().unwrap_or_default();
            let Ok(d) = self.host.call(
                "data",
                "distinct",
                json!({ "object": object, "field": field, "limit": 30 }),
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
                fields.push(json!({ "field": field, "name": p["name"].as_str().unwrap_or(field), "values": values }));
            }
        }
        for p in o["ai_properties"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|p| {
                ["classify", "sentiment", "yesno"].contains(&p["kind"].as_str().unwrap_or_default())
            })
            .take(4)
        {
            let field = format!("ai:{}", p["id"].as_str().unwrap_or_default());
            let Ok(d) = self.host.call(
                "data",
                "distinct",
                json!({ "object": object, "field": field, "limit": 30 }),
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
                fields.push(json!({ "field": field, "name": p["name"], "values": values }));
            }
        }
        Ok(json!({ "fields": fields }))
    }

    // ---------- rules ----------

    fn save_rule(&self, a: &Value) -> Rpc {
        let mut rule: Rule =
            serde_json::from_value(a.clone()).map_err(|_| user("error.bad_rule"))?;
        rule.validate().map_err(user)?;
        let store = self.store();
        let old = if rule.id.is_empty() {
            None
        } else {
            Some(store.rule(&rule.id).ok_or(user("error.not_found"))?)
        };
        let at = now();
        match &old {
            Some(o) => {
                rule.created_at = o.created_at.clone();
                rule.last_run = o.last_run.clone();
                rule.last_slot = o.last_slot.clone();
                let moved = o.check != rule.check
                    || o.time != rule.time
                    || o.weekday != rule.weekday
                    || o.window_from != rule.window_from
                    || o.window_to != rule.window_to
                    || o.timezone != rule.timezone
                    || (!o.enabled && rule.enabled);
                if moved {
                    rule.last_slot =
                        engine::slot(&rule, Zone::parse(&rule.timezone).local(Utc::now()));
                }
            }
            None => {
                rule.id = new_id();
                rule.created_at = at.clone();
                rule.last_run = None;
                // A slot that is already due when the rule is made does not run at once. `run_rule` does that.
                rule.last_slot = engine::slot(&rule, Zone::parse(&rule.timezone).local(Utc::now()));
            }
        }
        rule.updated_at = at;
        store.put_rule(&rule).map_err(|e| (-32603, e))?;
        Ok(json!(rule))
    }

    /// Evaluates one rule and sends what it raised. `manual` comes from `run_rule`: scheduled rules always send,
    /// and the repeat wait does not apply.
    pub fn run(
        &self,
        rule: Rule,
        manual: bool,
        slot: Option<String>,
        now_utc: DateTime<Utc>,
    ) -> Value {
        let store = self.store();
        let texts = self.texts();
        let lang = self.lang();
        let w = Writer {
            texts: &texts,
            lang: &lang,
        };
        let zone = Zone::parse(&rule.timezone);
        let slot_key = match &slot {
            Some(s) => s.clone(),
            None => format!(
                "run:{}",
                now_utc.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            ),
        };
        let sum = ModelSummary {
            host: &self.host,
            model: self.model(),
        };
        let out = if rule.is_cx() {
            crate::alert::cx::evaluate(
                &rule,
                &CxFacts(&self.host),
                &Data(&self.host),
                &w,
                &sum,
                now_utc,
                &slot_key,
            )
        } else if rule.kind == "report" && rule.metrics.is_empty() {
            Outcome {
                outcome: "sent".into(),
                period: slot_key.clone(),
                alert: Some(Alert {
                    rule: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    kind: rule.kind.clone(),
                    at: now_utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    period: slot_key.clone(),
                    status: "new".into(),
                    grain: rule.grain.clone(),
                    title: rule.name.clone(),
                    timezone: zone.name(),
                    ..Default::default()
                }),
                error: None,
            }
        } else {
            engine::evaluate(&rule, &Data(&self.host), &w, &sum, now_utc, &slot_key)
        };
        let mut out = out;
        if rule.kind == "report"
            && let Some(a) = out.alert.as_mut()
        {
            let extra = crate::alert::cx::report_lines(
                &rule,
                &CxFacts(&self.host),
                &lang,
                zone.local(now_utc),
            );
            a.summary.extend(extra);
            if a.text.is_empty() {
                a.text = a.summary.first().cloned().unwrap_or_default();
            }
        }
        let mut last = LastRun {
            at: now_utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            outcome: out.outcome.clone(),
            error: out.error.clone(),
            ..Default::default()
        };
        let mut alert_json = Value::Null;
        if let Some(mut a) = out.alert {
            a.id = new_id();
            a.manual = manual;
            let waiting = !manual
                && rule.watches_one()
                && rule.repeat_hours > 0
                && store
                    .last_alert_at(&rule.id)
                    .and_then(|t| DateTime::parse_from_rfc3339(&t).ok())
                    .is_some_and(|t| {
                        now_utc.signed_duration_since(t.with_timezone(&Utc))
                            < chrono::Duration::hours(rule.repeat_hours as i64)
                                - chrono::Duration::minutes(5)
                    });
            if waiting {
                last.outcome = "repeat_wait".into();
            } else {
                match store.add_alert(&a) {
                    Ok(true) => {
                        self.deliver(&mut a, &rule, &w, zone);
                        let _ = store.put_alert(&a);
                        last.alert = Some(a.id.clone());
                        last.slack_error = a
                            .deliveries
                            .iter()
                            .find(|d| d.kind == "slack" && !d.ok)
                            .and_then(|d| d.error.clone());
                        alert_json = json!(a);
                    }
                    Ok(false) => {
                        last.outcome = "duplicate".into();
                        if let Some(x) = store.alert_for(&rule.id, &a.period) {
                            last.alert = Some(x.id.clone());
                            alert_json = json!(x);
                        }
                    }
                    Err(e) => {
                        last.outcome = "error".into();
                        last.error = Some(e);
                    }
                }
            }
        }
        // Re-read so an edit made while the rule ran is kept.
        let mut fresh = store.rule(&rule.id).unwrap_or(rule);
        if last.outcome != "duplicate" || fresh.last_run.is_none() {
            fresh.last_run = Some(last.clone());
        }
        if let Some(s) = slot {
            fresh.last_slot = Some(s);
        }
        let _ = store.put_rule(&fresh);
        json!({ "outcome": last.outcome, "period": out.period, "error": last.error, "alert": alert_json, "rule": fresh })
    }

    fn tick(self: &Arc<Self>, at: DateTime<Utc>) {
        if self.ticking.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = self.clone();
        thread::spawn(move || {
            let store = app.store();
            for mut rule in store.rules().into_iter().filter(|r| r.enabled) {
                let Some(slot) = engine::slot(&rule, Zone::parse(&rule.timezone).local(at)) else {
                    continue;
                };
                if rule.last_slot.as_deref() == Some(slot.as_str()) {
                    continue;
                }
                // Mark the slot first: a run that fails or hangs is not repeated every minute.
                rule.last_slot = Some(slot.clone());
                let _ = store.put_rule(&rule);
                app.run(rule, false, Some(slot), at);
            }
            app.ticking.store(false, Ordering::SeqCst);
        });
    }

    // ---------- delivery ----------

    fn slack_body(a: &Alert, w: &Writer, zone: Zone) -> Value {
        let at = DateTime::parse_from_rfc3339(&a.at)
            .map(|d| zone.local(d.with_timezone(&Utc)))
            .unwrap_or_else(|_| zone.local(Utc::now()));
        let lines: Vec<String> = if a.kind == "anomaly" || a.kind == "threshold" {
            vec![a.text.clone()]
        } else {
            a.summary.iter().map(|l| format!("- {l}")).collect()
        };
        let esc = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let text = format!(
            "*{}*\n{}\n_{}_",
            esc(&a.title),
            lines.iter().map(|l| esc(l)).collect::<Vec<_>>().join("\n"),
            esc(&w.at_label(at))
        );
        json!({ "text": text })
    }

    fn post_slack(&self, body: &Value) -> Result<(), String> {
        let url = self.webhook().ok_or("error.slack_not_set")?;
        if !valid_webhook(&url) {
            return Err("error.slack_url".into());
        }
        match ureq::post(&url)
            .timeout(Duration::from_secs(15))
            .set("content-type", "application/json")
            .send_string(&body.to_string())
        {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(code, _)) => {
                eprintln!("slack: HTTP {code}");
                Err("error.slack_rejected".into())
            }
            Err(_) => Err("error.slack_network".into()),
        }
    }

    fn capture(
        &self,
        a: &Alert,
        rule: &Rule,
        w: &Writer,
        zone: Zone,
    ) -> Result<Option<String>, String> {
        let at = DateTime::parse_from_rfc3339(&a.at)
            .map(|d| zone.local(d.with_timezone(&Utc)))
            .unwrap_or_else(|_| zone.local(Utc::now()));
        let title = w.t("msg.task_title", &[("rule", a.title.clone())]);
        let mut body: Vec<String> = a.summary.clone();
        body.push(w.at_label(at));
        let mut args = crate::util::capture_args(&format!("{title}\n{}", body.join("\n")));
        if !rule.dest.project.is_empty() {
            args["project"] = json!(rule.dest.project);
        }
        let r = self.host.app("app.capture", args)?;
        Ok(r["ref"]
            .as_str()
            .or(r["id"].as_str())
            .or(r["item"]["ref"].as_str())
            .map(String::from))
    }

    fn deliver(&self, a: &mut Alert, rule: &Rule, w: &Writer, zone: Zone) {
        let level = if a.kind == "anomaly" || a.kind == "threshold" {
            "warn"
        } else {
            "info"
        };
        self.host.notice(
            "notice.alert",
            json!({ "rule": a.title, "text": a.text }),
            level,
        );
        a.deliveries.push(Delivery {
            kind: "app".into(),
            ok: true,
            at: now(),
            ..Default::default()
        });
        if rule.dest.slack {
            let r = self.post_slack(&Self::slack_body(a, w, zone));
            a.deliveries.push(Delivery {
                kind: "slack".into(),
                ok: r.is_ok(),
                at: now(),
                error: r.err(),
                ..Default::default()
            });
        }
        if rule.dest.task {
            let r = self.capture(a, rule, w, zone);
            let (ok, error, task) = match r {
                Ok(t) => (true, None, t),
                Err(e) => (
                    false,
                    Some(if e.to_lowercase().contains("forbidden") {
                        "error.task_forbidden".to_string()
                    } else {
                        "error.task_failed".to_string()
                    }),
                    None,
                ),
            };
            a.deliveries.push(Delivery {
                kind: "task".into(),
                ok,
                at: now(),
                error,
                r#ref: task,
            });
        }
    }

    fn resend(&self, id: &str, kind: &str) -> Rpc {
        let store = self.store();
        let mut a = store.alert(id).ok_or(user("error.not_found"))?;
        let rule = store.rule(&a.rule).unwrap_or_else(|| Rule {
            id: a.rule.clone(),
            name: a.rule_name.clone(),
            kind: a.kind.clone(),
            timezone: a.timezone.clone(),
            ..Default::default()
        });
        let texts = self.texts();
        let lang = self.lang();
        let w = Writer {
            texts: &texts,
            lang: &lang,
        };
        let zone = Zone::parse(&a.timezone);
        let d = match kind {
            "slack" => {
                *lock(&self.secret) = None;
                let r = self.post_slack(&Self::slack_body(&a, &w, zone));
                Delivery {
                    kind: "slack".into(),
                    ok: r.is_ok(),
                    at: now(),
                    error: r.err(),
                    ..Default::default()
                }
            }
            "task" => match self.capture(&a, &rule, &w, zone) {
                Ok(t) => Delivery {
                    kind: "task".into(),
                    ok: true,
                    at: now(),
                    r#ref: t,
                    ..Default::default()
                },
                Err(_) => Delivery {
                    kind: "task".into(),
                    ok: false,
                    at: now(),
                    error: Some("error.task_failed".into()),
                    ..Default::default()
                },
            },
            _ => return Err(user("error.bad_kind")),
        };
        let failed = d.error.clone();
        a.deliveries.retain(|x| x.kind != kind);
        a.deliveries.push(d);
        store.put_alert(&a).map_err(|e| (-32603, e))?;
        if kind == "slack"
            && let Some(mut r) = store.rule(&a.rule)
            && let Some(last) = r.last_run.as_mut()
            && last.alert.as_deref() == Some(a.id.as_str())
        {
            last.slack_error = failed;
            let _ = store.put_rule(&r);
        }
        Ok(json!(a))
    }

    // ---------- alerts ----------

    fn alerts(&self, a: &Value) -> Value {
        let store = self.store();
        let since = opt(a, "since");
        let status = opt(a, "status").filter(|x| x == "new" || x == "acked");
        let rule = opt(a, "rule");
        let limit = a["limit"].as_u64().unwrap_or(200).clamp(1, 500) as usize;
        let list = store.alerts(&AlertQuery {
            since: since.as_deref(),
            status: status.as_deref(),
            rule: rule.as_deref(),
            limit,
        });
        json!({ "alerts": list, "counts": { "new": store.count(Some("new")), "acked": store.count(Some("acked")), "all": store.count(None) } })
    }

    fn ack(&self, a: &Value) -> Rpc {
        let store = self.store();
        let targets: Vec<Alert> = if a["all"].as_bool() == Some(true) {
            store.alerts(&AlertQuery {
                status: Some("new"),
                limit: 100_000,
                ..Default::default()
            })
        } else {
            let mut ids = str_list(&a["ids"]);
            if let Some(id) = opt(a, "id") {
                ids.push(id);
            }
            ids.iter().filter_map(|i| store.alert(i)).collect()
        };
        let at = now();
        let mut n = 0;
        for mut x in targets.into_iter().filter(|x| x.status == "new") {
            x.status = "acked".into();
            x.acked_at = Some(at.clone());
            store.put_alert(&x).map_err(|e| (-32603, e))?;
            n += 1;
        }
        Ok(
            json!({ "acked": n, "counts": { "new": store.count(Some("new")), "acked": store.count(Some("acked")), "all": store.count(None) } }),
        )
    }
}
