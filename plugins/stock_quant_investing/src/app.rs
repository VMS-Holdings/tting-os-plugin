use crate::collect::Http;
use crate::host::{Host, Run};
use crate::news;
use crate::quant::{self, ModelSpec, Quant};
use crate::signals;
use crate::store::{self, MARKETS, Store, summary_rows};
use crate::vault::{self, Texts};
use chrono::{
    DateTime, Datelike, Duration as Days, NaiveTime, SecondsFormat, TimeZone, Utc, Weekday,
};
use chrono_tz::Tz;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const LANGS: [&str; 7] = ["en", "ja", "zh-Hans", "ko", "es", "fr", "pt-BR"];
const METHODS: [&str; 10] = [
    "status",
    "report",
    "stock",
    "run_now",
    "watch_add",
    "watch_remove",
    "paper",
    "quant_add",
    "quant_toggle",
    "quant_remove",
];
const USER_ERROR: i64 = -32000;
const NOT_FOUND: i64 = -32601;

type Rpc = Result<Value, (i64, String)>;

fn user(key: &str) -> (i64, String) {
    (USER_ERROR, key.to_string())
}

fn internal(e: String) -> (i64, String) {
    (-32603, e)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn market_tz(market: &str) -> Tz {
    if market == "kr" {
        chrono_tz::Asia::Seoul
    } else {
        chrono_tz::America::New_York
    }
}

fn default_time(market: &str) -> &'static str {
    if market == "kr" { "20:10" } else { "17:10" }
}

pub fn market_today(market: &str, now: DateTime<Utc>) -> String {
    now.with_timezone(&market_tz(market))
        .format("%Y-%m-%d")
        .to_string()
}

/// Weekdays after the configured time in the market's own time zone, once per market day.
pub fn due(market: &str, at: &str, last: Option<&str>, now: DateTime<Utc>) -> bool {
    let local = now.with_timezone(&market_tz(market));
    let Ok(t) = NaiveTime::parse_from_str(at, "%H:%M") else {
        return false;
    };
    let weekday = !matches!(local.weekday(), Weekday::Sat | Weekday::Sun);
    weekday && local.time() >= t && last != Some(local.format("%Y-%m-%d").to_string().as_str())
}

/// Next scheduled run as an instant, for the screen.
pub fn next_run(market: &str, at: &str, last: Option<&str>, now: DateTime<Utc>) -> Option<String> {
    let tz = market_tz(market);
    let t = NaiveTime::parse_from_str(at, "%H:%M").ok()?;
    let today = now.with_timezone(&tz).date_naive();
    (0..8)
        .find_map(|d| {
            let day = today + Days::days(d);
            if matches!(day.weekday(), Weekday::Sat | Weekday::Sun)
                || last == Some(day.to_string().as_str())
            {
                return None;
            }
            let when = tz
                .from_local_datetime(&day.and_time(t))
                .earliest()?
                .with_timezone(&Utc);
            (when > now || (d == 0 && last != Some(day.to_string().as_str())))
                .then(|| when.max(now))
        })
        .map(|w| w.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn markets_of(sel: &str) -> Vec<String> {
    match sel {
        "kr" | "us" => vec![sel.to_string()],
        _ => MARKETS.iter().map(|m| m.to_string()).collect(),
    }
}

#[derive(Clone, Default)]
struct Env {
    dir: PathBuf,
    data: PathBuf,
    db: PathBuf,
    lang: String,
    config: Value,
    vaults: Map<String, Value>,
    platform: String,
}

#[derive(Clone, Serialize)]
struct Job {
    markets: Vec<String>,
    market: String,
    stage: String,
    done: usize,
    total: usize,
    started_at: String,
}

pub struct App {
    pub host: Host,
    env: RwLock<Env>,
    job: Mutex<Option<Job>>,
    last: Mutex<Map<String, Value>>,
    registry: Mutex<()>,
    tools: Mutex<Option<(Instant, Value)>>,
}

impl App {
    fn new() -> Self {
        App {
            host: Host::new(),
            env: RwLock::new(Env::default()),
            job: Mutex::new(None),
            last: Mutex::new(Map::new()),
            registry: Mutex::new(()),
            tools: Mutex::new(None),
        }
    }

    fn env(&self) -> Env {
        self.env.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn store(&self) -> Store {
        let env = self.env();
        Store::new(&env.data, &env.db)
    }

    fn quant(&self) -> Quant<'_> {
        let env = self.env();
        Quant {
            host: Some(&self.host),
            store: self.store(),
            windows: env.platform.starts_with("windows"),
        }
    }

    fn cfg_str(&self, key: &str, default: &str) -> String {
        self.env().config[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(default)
            .to_string()
    }

    fn time_of(&self, market: &str) -> String {
        self.cfg_str(&format!("{market}_time"), default_time(market))
    }

    fn limit(&self) -> usize {
        self.env().config["universe_size"]
            .as_f64()
            .map_or(100, |v| v as usize)
            .clamp(3, 200)
    }

    fn output_lang(&self) -> String {
        let env = self.env();
        let chosen = env.config["language"].as_str().unwrap_or("system");
        [chosen, env.lang.as_str()]
            .into_iter()
            .find(|l| LANGS.contains(l))
            .unwrap_or("en")
            .to_string()
    }

    fn handle(self: &Arc<Self>, method: &str, p: &Value) -> Rpc {
        match method {
            "activate" => self.activate(&p["host"]),
            "call" => self.call(p["method"].as_str().unwrap_or_default(), &p["args"]),
            "tick" => {
                self.tick(Utc::now());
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
            "page" => Ok(Value::Null),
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
            env.db = store::db_path(&env.data, h["db_path"].as_str());
            env.lang = h["lang"]
                .as_str()
                .map(String::from)
                .or_else(|| std::env::var("TTING_OS_LANG").ok())
                .unwrap_or_else(|| "en".into());
            env.config = h["config"].clone();
            env.vaults = h["vaults"].as_object().cloned().unwrap_or_default();
            env.platform = h["platform"]
                .as_str()
                .unwrap_or(std::env::consts::OS)
                .to_string();
        }
        fs::create_dir_all(self.env().data).map_err(|e| internal(e.to_string()))?;
        match self.store().import_legacy() {
            Ok(0) => {}
            Ok(n) => eprintln!("moved {n} reports from JSON files to SQLite"),
            Err(e) => return Err(internal(format!("storage: {e}"))),
        }
        Ok(json!({ "methods": METHODS, "tick": true, "page": false }))
    }

    fn call(self: &Arc<Self>, method: &str, args: &Value) -> Rpc {
        let arg = |k: &str| args[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        let store = self.store();
        let today = market_today("kr", Utc::now());
        match method {
            "status" => Ok(self.status()),
            "report" => self.report(arg("date"), arg("market")),
            "stock" => {
                let t =
                    store::clean_ticker(arg("ticker").unwrap_or_default()).map_err(|e| user(&e))?;
                let (stock, meta) = store.find_stock(&t).ok_or(user("error.no_report"))?;
                let watching = store.watchlist().iter().any(|w| w["ticker"] == t);
                Ok(json!({ "stock": stock, "meta": meta, "watching": watching }))
            }
            "run_now" => {
                let sel = arg("market")
                    .map(String::from)
                    .unwrap_or_else(|| self.cfg_str("markets", "both"));
                Ok(json!({ "started": self.start(markets_of(&sel), false) }))
            }
            "watch_add" => store
                .watch_add(
                    arg("ticker").unwrap_or_default(),
                    arg("market"),
                    arg("note"),
                    &today,
                )
                .map_err(|e| user(&e)),
            "watch_remove" => store
                .watch_remove(arg("ticker").unwrap_or_default())
                .map(|r| json!({ "removed": r }))
                .map_err(|e| user(&e)),
            "paper" => Ok(self.paper()),
            "quant_add" => self.quant_add(args),
            "quant_toggle" => self.edit_registry(|reg| {
                let id = arg("id").ok_or(user("error.not_found"))?;
                let m = reg
                    .models
                    .iter_mut()
                    .find(|m| m.id == id)
                    .ok_or(user("error.not_found"))?;
                m.enabled = args["enabled"].as_bool().unwrap_or(!m.enabled);
                Ok(json!({ "id": id, "enabled": m.enabled }))
            }),
            "quant_remove" => {
                let id = arg("id").ok_or(user("error.not_found"))?.to_string();
                let r = self.edit_registry(|reg| {
                    let before = reg.models.len();
                    reg.models.retain(|m| !(m.id == id && m.kind == "github"));
                    if reg.models.len() == before {
                        return Err(user("error.not_found"));
                    }
                    Ok(json!({ "removed": id }))
                })?;
                if quant::valid_id(&id) {
                    let _ = fs::remove_dir_all(self.store().quant_dir().join("models").join(&id));
                }
                Ok(r)
            }
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    fn edit_registry(&self, f: impl FnOnce(&mut quant::Registry) -> Rpc) -> Rpc {
        let _guard = lock(&self.registry);
        let q = self.quant();
        let mut reg = q.registry();
        let out = f(&mut reg)?;
        q.save_registry(&reg).map_err(internal)?;
        Ok(out)
    }

    fn quant_add(&self, args: &Value) -> Rpc {
        let s = |k: &str| args[k].as_str().unwrap_or_default().trim().to_string();
        let repo = s("repo");
        if !(repo.starts_with("https://") || repo.starts_with("file://"))
            || repo.contains(char::is_whitespace)
        {
            return Err(user("error.bad_repo"));
        }
        let commit = s("commit").to_ascii_lowercase();
        if !quant::valid_sha(&commit) {
            return Err(user("error.bad_commit"));
        }
        let entry = s("entry");
        let entry_ok = !entry.is_empty()
            && !entry.starts_with(['/', '\\'])
            && entry
                .split(['/', '\\'])
                .all(|p| !p.is_empty() && p != "." && p != "..");
        if !entry_ok {
            return Err(user("error.bad_entry"));
        }
        let deps: Vec<String> = s("deps")
            .split([',', '\n', ' '])
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(String::from)
            .collect();
        quant::check_pinned(&deps.join("\n")).map_err(|_| user("error.not_pinned"))?;
        let description: String = s("description").chars().take(200).collect();
        self.edit_registry(|reg| {
            let base = quant::id_from_repo(&repo);
            let base = if quant::valid_id(&base) {
                base
            } else {
                "model".into()
            };
            let id = (1..)
                .map(|n| {
                    if n == 1 {
                        base.clone()
                    } else {
                        format!("{base}-{n}")
                    }
                })
                .find(|id| !reg.models.iter().any(|m| &m.id == id))
                .expect("free id");
            reg.models.push(ModelSpec {
                id: id.clone(),
                kind: "github".into(),
                entry,
                deps,
                enabled: true,
                repo: Some(repo),
                commit: Some(commit),
                description,
            });
            Ok(json!({ "id": id }))
        })
    }

    fn tools(&self, needed: bool) -> Value {
        if !needed {
            return Value::Null;
        }
        if let Some((at, v)) = lock(&self.tools).as_ref()
            && at.elapsed() < Duration::from_secs(60)
        {
            return v.clone();
        }
        let check = |cmd: &str| {
            self.host
                .run(
                    cmd,
                    &["--version".to_string()],
                    Run {
                        timeout_ms: 15_000,
                        ..Run::default()
                    },
                )
                .is_ok_and(|r| r.code == 0)
        };
        let v = json!({ "git": check("git"), "uv": check("uv") });
        *lock(&self.tools) = Some((Instant::now(), v.clone()));
        v
    }

    fn status(&self) -> Value {
        let store = self.store();
        let q = self.quant();
        let reg = q.registry();
        let paper = q.paper();
        let now = Utc::now();
        let selected = markets_of(&self.cfg_str("markets", "both"));
        let state = store.state();
        let schedule: Map<String, Value> = MARKETS
            .iter()
            .map(|m| {
                let at = self.time_of(m);
                let next = selected
                    .contains(&m.to_string())
                    .then(|| next_run(m, &at, state["last_run"][*m].as_str(), now))
                    .flatten();
                (m.to_string(), json!({ "time": at, "tz": market_tz(m).name(), "next": next, "selected": selected.contains(&m.to_string()) }))
            })
            .collect();
        let reports: Vec<Value> = store
            .reports()
            .into_iter()
            .take(120)
            .map(|(d, m)| json!({ "date": d, "market": m }))
            .collect();
        let needs_tools = reg.models.iter().any(|m| m.enabled && m.kind == "github");
        json!({
            "job": *lock(&self.job), "last": *lock(&self.last), "schedule": schedule, "reports": reports,
            "watchlist": store.watchlist(), "quant": quant::board(&paper, &reg, &market_today("kr", now)),
            "rotation": quant::rotation(&paper, &reg), "tools": self.tools(needs_tools),
            "output_lang": self.output_lang(), "universe_size": self.limit(),
        })
    }

    fn report(&self, date: Option<&str>, market: Option<&str>) -> Rpc {
        let rep = self
            .store()
            .report(date, market)
            .ok_or(user("error.no_report"))?;
        Ok(json!({
            "date": rep["date"], "market": rep["market"], "data_date": rep["data_date"], "index": rep["index"],
            "generated_at": rep["generated_at"], "elapsed_s": rep["elapsed_s"], "errors": rep["errors"],
            "model_cost_usd": rep["model_cost_usd"], "quant_models": rep["quant_models"], "vault_file": rep["vault_file"],
            "lang": rep["lang"], "items": summary_rows(&rep),
        }))
    }

    fn paper(&self) -> Value {
        let store = self.store();
        let q = self.quant();
        let reg = q.registry();
        let paper = q.paper();
        let latest: HashMap<String, Value> = MARKETS
            .iter()
            .filter_map(|m| Some((m.to_string(), store.report(None, Some(m))?)))
            .collect();
        let lookup = |market: &str, t: &str| {
            latest.get(market).and_then(|r| {
                r["stocks"]
                    .as_array()?
                    .iter()
                    .find(|s| s["ticker"] == t)
                    .cloned()
            })
        };
        let models: Vec<Value> = reg
            .models
            .iter()
            .filter_map(|spec| {
                let m = paper.models.get(&spec.id)?;
                let portfolios: Vec<Value> = m
                    .portfolios
                    .iter()
                    .rev()
                    .map(|p| {
                        let picks: Vec<Value> = p
                            .picks
                            .iter()
                            .map(|(t, entry)| {
                                let s = lookup(&p.market, t);
                                let now = s.as_ref().and_then(|s| s["price"].as_f64());
                                let ret = now.filter(|_| *entry > 0.0).map(|n| signals::clean((n / entry - 1.0) * 100.0));
                                json!({
                                    "ticker": t, "name": s.as_ref().map_or(Value::Null, |s| s["name"].clone()),
                                    "currency": s.as_ref().map_or(Value::Null, |s| s["currency"].clone()),
                                    "entry": entry, "now": now, "ret": ret,
                                })
                            })
                            .collect();
                        json!({ "date": p.date, "market": p.market, "last_ret": p.last_ret.map(signals::clean), "picks": picks })
                    })
                    .collect();
                let closed: Vec<Value> = m.closed.iter().rev().take(10).map(|c| json!(c)).collect();
                Some(json!({ "id": spec.id, "status": m.status, "portfolios": portfolios, "closed": closed }))
            })
            .collect();
        json!({ "models": models, "rotation": quant::rotation(&paper, &reg) })
    }

    fn set_job(&self, f: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.job).as_mut() {
            f(job);
        }
    }

    fn start(self: &Arc<Self>, markets: Vec<String>, scheduled: bool) -> bool {
        {
            let mut slot = lock(&self.job);
            if slot.is_some() || markets.is_empty() {
                return false;
            }
            *slot = Some(Job {
                market: markets[0].clone(),
                markets: markets.clone(),
                stage: "collect".into(),
                done: 0,
                total: 0,
                started_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            });
        }
        let app = self.clone();
        thread::spawn(move || {
            for m in &markets {
                let started = Instant::now();
                let date = market_today(m, Utc::now());
                if scheduled {
                    app.store().set_last_run(m, &date);
                }
                app.set_job(|j| {
                    j.market = m.clone();
                    j.stage = "collect".into();
                    j.done = 0;
                    j.total = 0;
                });
                let result = catch_unwind(AssertUnwindSafe(|| app.run_market(m, &date)))
                    .unwrap_or_else(|_| Err("error.crashed".into()));
                let finished = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
                let entry = match &result {
                    Ok(v) => {
                        app.host.notify(
                            &format!("notify.done_{m}"),
                            json!({ "count": v["count"] }),
                            "info",
                        );
                        json!({ "finished_at": finished, "ok": true, "date": date, "elapsed_s": started.elapsed().as_secs(), "result": v })
                    }
                    Err(e) => {
                        app.host.notify(
                            &format!("notify.failed_{m}"),
                            json!({ "error": e }),
                            "error",
                        );
                        json!({ "finished_at": finished, "ok": false, "date": date, "error": e })
                    }
                };
                lock(&app.last).insert(m.clone(), entry);
            }
            *lock(&app.job) = None;
        });
        true
    }

    fn run_market(&self, market: &str, date: &str) -> Result<Value, String> {
        let env = self.env();
        let lang = self.output_lang();
        let mut rep = Http::new().collect(market, self.limit(), date, &|done, total| {
            self.set_job(|j| {
                j.done = done;
                j.total = total;
            })
        })?;
        let mut stocks = rep["stocks"].as_array().cloned().unwrap_or_default();
        let mut errors: Vec<Value> = rep["errors"].as_array().cloned().unwrap_or_default();
        let mut cost = 0.0;
        let model = self.cfg_str("model", "auto");
        if model != "off" {
            self.set_job(|j| j.stage = "news".into());
            let (c, errs) = news::summarize(&self.host, &model, &lang, &mut stocks);
            cost += c;
            errors.extend(errs.into_iter().map(Value::String));
        }
        self.set_job(|j| j.stage = "quant".into());
        let (scores, board) = self
            .quant()
            .run_all(market, date, &stocks)
            .unwrap_or_else(|e| {
                errors.push(json!(format!("quant: {e}")));
                (HashMap::new(), vec![])
            });
        for s in stocks.iter_mut() {
            let t = s["ticker"].as_str().unwrap_or_default().to_string();
            signals::finish(
                s,
                quant::stock_signal(scores.get(&t).cloned().unwrap_or_else(|| json!({}))),
            );
        }
        let count = stocks.len();
        rep["stocks"] = Value::Array(stocks);
        rep["quant_models"] = json!(board);
        rep["model_cost_usd"] = json!(cost);
        rep["lang"] = json!(lang);
        self.set_job(|j| j.stage = "save".into());
        let store = self.store();
        store.fill_watch_names(&rep);
        let vault_name = self.cfg_str("save_vault", "default");
        match env.vaults.get(&vault_name).and_then(Value::as_str) {
            Some(dir) => {
                let texts = Texts::load(&env.dir, &lang);
                match vault::write(&PathBuf::from(dir), &rep, &store.watchlist(), &texts) {
                    Ok(p) => rep["vault_file"] = json!(p),
                    Err(e) => errors.push(json!(format!("vault: {e}"))),
                }
            }
            None => errors.push(json!(format!("vault: {vault_name} not found"))),
        }
        rep["errors"] = Value::Array(errors);
        store.save_report(&rep)?;
        Ok(
            json!({ "count": count, "cost_usd": cost, "vault_file": rep["vault_file"], "errors": rep["errors"].as_array().map_or(0, Vec::len) }),
        )
    }

    fn tick(self: &Arc<Self>, now: DateTime<Utc>) {
        if lock(&self.job).is_some() {
            return;
        }
        let state = self.store().state();
        let due_markets: Vec<String> = markets_of(&self.cfg_str("markets", "both"))
            .into_iter()
            .filter(|m| {
                due(
                    m,
                    &self.time_of(m),
                    state["last_run"][m.as_str()].as_str(),
                    now,
                )
            })
            .collect();
        self.start(due_markets, true);
    }
}

fn response(id: Value, result: Rpc) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    }
}

pub fn serve() {
    let app = Arc::new(App::new());
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(method) = msg["method"].as_str().map(str::to_string) else {
            app.host.deliver(msg);
            continue;
        };
        if method == "dispose" {
            if let Some(id) = msg.get("id") {
                app.host.send(&response(id.clone(), Ok(Value::Null)));
            }
            break;
        }
        let app = app.clone();
        thread::spawn(move || {
            let result = app.handle(&method, &msg["params"]);
            if let Some(id) = msg.get("id") {
                app.host.send(&response(id.clone(), result));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn schedule_uses_each_market_time_zone() {
        // 2026-12-11 is a Friday. 20:10 KST = 11:10 UTC; 17:10 EST = 22:10 UTC.
        assert!(due("kr", "20:10", None, utc("2026-12-11T11:10:00Z")));
        assert!(!due("kr", "20:10", None, utc("2026-12-11T11:09:00Z")));
        assert!(!due(
            "kr",
            "20:10",
            Some("2026-12-11"),
            utc("2026-12-11T12:00:00Z")
        ));
        assert!(due(
            "us",
            "17:10",
            Some("2026-12-10"),
            utc("2026-12-11T22:10:00Z")
        ));
        assert!(!due("us", "17:10", None, utc("2026-12-11T22:09:00Z")));
        assert!(!due("kr", "20:10", None, utc("2026-12-12T12:00:00Z")));
        assert!(!due("us", "17:10", None, utc("2026-12-12T23:00:00Z")));
        assert!(!due("kr", "bad", None, utc("2026-12-11T12:00:00Z")));
        assert_eq!(
            market_today("us", utc("2026-12-12T02:00:00Z")),
            "2026-12-11"
        );
        assert_eq!(
            market_today("kr", utc("2026-12-11T16:00:00Z")),
            "2026-12-12"
        );
    }

    #[test]
    fn next_run_skips_weekends_and_done_days() {
        let fri_noon_kst = utc("2026-12-11T03:00:00Z");
        assert_eq!(
            next_run("kr", "20:10", None, fri_noon_kst).as_deref(),
            Some("2026-12-11T11:10:00Z")
        );
        assert_eq!(
            next_run("kr", "20:10", Some("2026-12-11"), fri_noon_kst).as_deref(),
            Some("2026-12-14T11:10:00Z")
        );
        let fri_late = utc("2026-12-11T13:00:00Z");
        assert_eq!(
            next_run("kr", "20:10", None, fri_late).as_deref(),
            Some("2026-12-11T13:00:00Z")
        );
        assert_eq!(
            next_run("us", "17:10", None, utc("2026-12-12T15:00:00Z")).as_deref(),
            Some("2026-12-14T22:10:00Z")
        );
    }

    #[test]
    fn market_selection() {
        assert_eq!(markets_of("both"), vec!["kr", "us"]);
        assert_eq!(markets_of("us"), vec!["us"]);
    }
}
