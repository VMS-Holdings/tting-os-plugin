use crate::discover::{self, Discovery, Pick};
use crate::export;
use crate::fetch::{self, Candidate, Page};
use crate::generate;
use crate::host::Host;
use crate::scene::{Ctx, Mode, render};
use crate::store::{Item, Source, Store, expires_in_days, now, url_id, valid_id, write_atomic};
use crate::text::{clip, domain, slug};
use crate::tts;
use chrono::{DateTime, Local, NaiveTime, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const LANGS: [&str; 7] = ["en", "ja", "zh-Hans", "ko", "es", "fr", "pt-BR"];
const METHODS: [&str; 11] = [
    "overview",
    "add_source",
    "add_sources",
    "remove_source",
    "fetch_now",
    "discover",
    "item",
    "save",
    "export",
    "regenerate",
    "delete",
];
const USER_ERROR: i64 = -32000;
const NOT_FOUND: i64 = -32601;

type Rpc = Result<Value, (i64, String)>;

fn user(key: &str) -> (i64, String) {
    (USER_ERROR, key.to_string())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Default)]
struct Env {
    dir: PathBuf,
    data: PathBuf,
    db: PathBuf,
    lang: String,
    config: Value,
    vaults: Map<String, Value>,
    page_base: String,
}

#[derive(Clone, Serialize)]
struct Job {
    kind: String,
    item: Option<String>,
    done: usize,
    total: usize,
}

/// The search for blogs. It has its own slot: it runs while a fetch or an export does, one at a time.
#[derive(Clone, Serialize)]
struct Hunt {
    stage: &'static str,
    done: usize,
    total: usize,
}

type Net = Arc<dyn Fn(&str) -> Result<Page, String> + Send + Sync>;
type Ai = Arc<dyn Fn(Value) -> Result<Value, String> + Send + Sync>;

pub struct App {
    pub host: Host,
    env: RwLock<Env>,
    job: Mutex<Option<Job>>,
    hunt: Mutex<Option<Hunt>>,
    /// Set when a fetch was asked for while another job ran: it starts when that job ends.
    fetch_after: AtomicBool,
    tools: Mutex<Option<(Instant, Value)>>,
    purged: Mutex<Option<Instant>>,
    items: Mutex<()>,
    /// One change of the blog list at a time, so a fetch does not write back a list that changed meanwhile.
    sources: Mutex<()>,
    /// Pages for fetching, and for checking suggested blogs (shorter waits). Tests put made-up pages here.
    net: Net,
    probe: Net,
    /// The model for the search when not the host's (tests).
    ai: Option<Ai>,
}

fn markdown(md: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};
    let safe = |url: &str| {
        ["http://", "https://", "mailto:"]
            .iter()
            .any(|p| url.starts_with(p))
    };
    let mut links: Vec<bool> = Vec::new();
    let events = Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH)
        .filter_map(|ev| match ev {
            Event::Html(s) | Event::InlineHtml(s) => Some(Event::Text(s)),
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let ok = safe(&dest_url);
                links.push(ok);
                ok.then_some(Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                }))
            }
            Event::End(TagEnd::Link) => links
                .pop()
                .unwrap_or(false)
                .then_some(Event::End(TagEnd::Link)),
            Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => None,
            other => Some(other),
        });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

fn yaml(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', " ")
    )
}

impl App {
    fn new() -> Self {
        App {
            host: Host::new(),
            env: RwLock::new(Env::default()),
            job: Mutex::new(None),
            hunt: Mutex::new(None),
            fetch_after: AtomicBool::new(false),
            tools: Mutex::new(None),
            purged: Mutex::new(None),
            items: Mutex::new(()),
            sources: Mutex::new(()),
            net: Arc::new(fetch::get),
            probe: Arc::new(fetch::probe),
            ai: None,
        }
    }

    fn env(&self) -> Env {
        self.env.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn store(&self) -> Store {
        let env = self.env();
        Store::new(&env.data, &env.db)
    }

    fn cfg(&self, key: &str) -> Value {
        self.env().config[key].clone()
    }

    fn cfg_num(&self, key: &str, default: i64, min: i64, max: i64) -> i64 {
        self.cfg(key)
            .as_f64()
            .map_or(default, |v| v as i64)
            .clamp(min, max)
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

    fn message(&self, lang: &str, key: &str) -> String {
        let read = |l: &str| -> Option<Value> {
            serde_json::from_str(
                &fs::read_to_string(self.env().dir.join("locales").join(format!("{l}.json")))
                    .ok()?,
            )
            .ok()
        };
        let pointer = format!("/{}", key.replace('.', "/"));
        read(lang)
            .and_then(|m| {
                m.pointer(&pointer)
                    .and_then(Value::as_str)
                    .map(String::from)
            })
            .or_else(|| {
                read("en").and_then(|m| {
                    m.pointer(&pointer)
                        .and_then(Value::as_str)
                        .map(String::from)
                })
            })
            .unwrap_or_else(|| key.to_string())
    }

    fn snapshot(&self) {
        let env = self.env();
        let settings = json!({ "config": env.config, "lang": env.lang, "vaults": env.vaults });
        let _ = Store::new(&env.data, &env.db).save_settings(&settings);
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Item)) -> Result<Item, String> {
        let _guard = lock(&self.items);
        let store = self.store();
        let mut item = store.item(id).ok_or("error.not_found")?;
        f(&mut item);
        store.save_item(&item)?;
        Ok(item)
    }

    fn handle(self: &Arc<Self>, method: &str, p: &Value) -> Rpc {
        match method {
            "activate" => self.activate(&p["host"]),
            "call" => self.call(p["method"].as_str().unwrap_or_default(), &p["args"]),
            "tick" => {
                self.tick();
                Ok(Value::Null)
            }
            "page" => Ok(self.page(p["path"].as_str().unwrap_or_default())),
            "config_changed" => {
                self.env.write().unwrap_or_else(|e| e.into_inner()).config = p["config"].clone();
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
            env.db = crate::store::db_path(&env.data, h["db_path"].as_str());
            env.lang = h["lang"]
                .as_str()
                .map(String::from)
                .or_else(|| std::env::var("TTING_TASK_MANAGER_LANG").ok())
                .unwrap_or_else(|| "en".into());
            env.config = h["config"].clone();
            env.vaults = h["vaults"].as_object().cloned().unwrap_or_default();
            env.page_base = h["page_base_url"]
                .as_str()
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_string();
        }
        fs::create_dir_all(self.env().data).map_err(|e| (-32603, e.to_string()))?;
        match self.store().import_json_files() {
            Ok(0) => {}
            Ok(n) => eprintln!("moved {n} items from JSON files to SQLite"),
            Err(e) => return Err((-32603, format!("storage: {e}"))),
        }
        self.snapshot();
        for item in self
            .store()
            .items()
            .into_iter()
            .filter(|i| i.status == "queued" || i.status == "working")
        {
            let _ = self.update(&item.id, |i| {
                i.status = "failed".into();
                i.error = Some("error.interrupted".into());
            });
        }
        Ok(json!({ "methods": METHODS, "tick": true, "page": true }))
    }

    fn call(self: &Arc<Self>, method: &str, args: &Value) -> Rpc {
        let id = args["id"].as_str().unwrap_or_default();
        match method {
            "overview" => Ok(self.overview()),
            "add_source" => self.add_source(args["url"].as_str().unwrap_or_default()),
            "add_sources" => self.add_sources(&args["ids"]),
            "remove_source" => {
                let _guard = lock(&self.sources);
                let store = self.store();
                let sources: Vec<_> = store.sources().into_iter().filter(|s| s.id != id).collect();
                store.save_sources(&sources).map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            "fetch_now" => Ok(json!({ "started": self.start_fetch(false) })),
            "discover" => self.start_discover(args["interest"].as_str().unwrap_or_default()),
            "item" => self.item(id),
            "save" => self
                .save(id)
                .map(|(at, path)| json!({ "saved_at": at, "path": path })),
            "export" => self.start_export(id),
            "regenerate" => {
                self.store().item(id).ok_or(user("error.not_found"))?;
                let target = id.to_string();
                let job = Job {
                    kind: "regenerate".into(),
                    item: Some(target.clone()),
                    done: 0,
                    total: 1,
                };
                Ok(json!({ "started": self.start_job(job, move |app| {
                    let _ = app.process(&target, None);
                }) }))
            }
            "delete" => {
                if lock(&self.job)
                    .as_ref()
                    .is_some_and(|j| j.item.as_deref() == Some(id))
                {
                    return Err(user("error.busy"));
                }
                let _guard = lock(&self.items);
                self.store().delete_item(id).map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            _ => Err((NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    fn tools(&self) -> Value {
        if let Some((at, v)) = lock(&self.tools).as_ref()
            && at.elapsed() < Duration::from_secs(60)
        {
            return v.clone();
        }
        let check = |cmd: &str, arg: &str| {
            self.host
                .run(cmd, &[arg.to_string()], 15_000)
                .is_ok_and(|r| r.code == 0)
        };
        let v = json!({ "edge_tts": check("edge-tts", "--version"), "ffmpeg": check("ffmpeg", "-version") });
        *lock(&self.tools) = Some((Instant::now(), v.clone()));
        v
    }

    fn thumb(item: &Item) -> Option<String> {
        let scene = item.scenes.first()?;
        let ctx = Ctx {
            index: 0,
            count: item.scenes.len(),
            duration_ms: scene.duration_ms,
            lang: &item.lang,
            site: &item.site,
        };
        Some(render(scene, &ctx, Mode::At(scene.duration_ms)))
    }

    fn overview(&self) -> Value {
        let store = self.store();
        let retention = self.cfg_num("retention_days", 90, 7, 365);
        let now = Utc::now();
        let items: Vec<Value> = store
            .items()
            .iter()
            .map(|i| {
                json!({
                    "id": i.id, "title": i.display_title(), "site": i.site, "url": i.url, "status": i.status, "error": i.error,
                    "published_at": i.published_at, "fetched_at": i.fetched_at, "saved": i.saved_at.is_some(),
                    "expires_in_days": expires_in_days(i, retention, now), "duration_ms": i.total_ms(),
                    "has_video": i.video_path.is_some(), "thumb": Self::thumb(i),
                })
            })
            .collect();
        let sources = store.sources();
        json!({
            "sources": sources_view(&sources, now), "items": items, "job": lock(&self.job).clone(), "lang": self.output_lang(),
            "tools": self.tools(), "discover": self.discover_view(&store, &sources, now),
        })
    }

    /// The search box and the last search, without the blogs followed since, each pick with its default check.
    fn discover_view(&self, store: &Store, sources: &[Source], now: DateTime<Utc>) -> Value {
        let max = self.cfg_num("max_shorts", 10, 1, 20);
        let result = store.get::<Option<Discovery>>("discover").map(|d| {
            let picks: Vec<Value> = d
                .picks
                .iter()
                .filter(|p| !discover::followed(p, sources))
                .map(|p| {
                    let a = discover::assess(p, max, now);
                    let mut v = json!(p);
                    v["checked"] = json!(a.checked);
                    v["why"] = json!(a.why);
                    v["flags"] = json!(a.flags);
                    v
                })
                .collect();
            let mut v = json!(d);
            v["picks"] = json!(picks);
            v
        });
        json!({ "job": lock(&self.hunt).clone(), "interest": store.get::<String>("discover_interest"), "result": result, "max_shorts": max })
    }

    fn add_source(self: &Arc<Self>, url: &str) -> Rpc {
        let url = url.trim();
        let parsed = url::Url::parse(url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some());
        if parsed.is_none() {
            return Err(user("error.invalid_url"));
        }
        let store = self.store();
        if let Some(s) = store.sources().into_iter().find(|s| s.url == url) {
            return Ok(json!(s));
        }
        let source = fetch::detect(url, &*self.net).map_err(|e| {
            eprintln!("detect {url}: {e}");
            user("error.fetch")
        })?;
        {
            let _guard = lock(&self.sources);
            let mut sources = store.sources();
            if let Some(s) = sources.iter().find(|s| s.url == url) {
                return Ok(json!(s));
            }
            sources.push(source.clone());
            store.save_sources(&sources).map_err(|e| (-32603, e))?;
        }
        self.fetch_soon();
        Ok(json!(source))
    }

    /// Adds the picked blogs of the last search in one go, then fetches once.
    fn add_sources(self: &Arc<Self>, ids: &Value) -> Rpc {
        let ids: Vec<&str> = ids
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if ids.is_empty() {
            return Err(user("error.none_picked"));
        }
        let store = self.store();
        let picks = store
            .get::<Option<Discovery>>("discover")
            .map(|d| d.picks)
            .unwrap_or_default();
        let chosen: Vec<&Pick> = picks
            .iter()
            .filter(|p| ids.contains(&p.id.as_str()))
            .collect();
        if chosen.is_empty() {
            return Err(user("error.discover_gone"));
        }
        let added = {
            let _guard = lock(&self.sources);
            let mut sources = store.sources();
            let new = picked_sources(&chosen, &sources);
            sources.extend(new.iter().cloned());
            store.save_sources(&sources).map_err(|e| (-32603, e))?;
            new.len()
        };
        let fetch = match added {
            0 => "none",
            _ if self.fetch_soon() => "started",
            _ => "queued",
        };
        Ok(json!({ "added": added, "fetch": fetch }))
    }

    fn start_discover(self: &Arc<Self>, interest: &str) -> Rpc {
        let interest = clip(interest, discover::INTEREST_MAX);
        if interest.is_empty() {
            return Err(user("error.no_interest"));
        }
        {
            let mut slot = lock(&self.hunt);
            if slot.is_some() {
                return Err(user("error.busy"));
            }
            *slot = Some(Hunt {
                stage: "suggest",
                done: 0,
                total: 0,
            });
        }
        let _ = self.store().put("discover_interest", &interest);
        let app = self.clone();
        thread::spawn(move || {
            if catch_unwind(AssertUnwindSafe(|| app.run_discover(&interest))).is_err() {
                eprintln!("discover panicked");
            }
            *lock(&app.hunt) = None;
        });
        Ok(json!({ "started": true }))
    }

    fn run_discover(&self, interest: &str) {
        let store = self.store();
        let following = store.sources();
        let lang = self.output_lang();
        let ask = discover::Ask {
            interest,
            lang: &lang,
            following: &following,
            now: Utc::now(),
        };
        let model = |params: Value| self.model_json(params);
        let progress = |stage: &'static str, done: usize, total: usize| {
            *lock(&self.hunt) = Some(Hunt { stage, done, total });
        };
        let found = discover::run(&ask, &model, &*self.probe, &progress);
        if let Err(e) = store.put("discover", &found) {
            eprintln!("discover save: {e}");
        }
        match found.picks.len() {
            0 => self.host.notify("notice.discover_none", json!({}), "warn"),
            n => self
                .host
                .notify("notice.discovered", json!({ "count": n }), "info"),
        }
    }

    /// `host.model_json` with the model of the settings, the way the articles are written.
    fn model_json(&self, mut params: Value) -> Result<Value, String> {
        if let Some(ai) = &self.ai {
            return ai(params);
        }
        let model = self.cfg("model").as_str().unwrap_or("auto").to_string();
        if model.is_empty() || model == "auto" {
            params["role"] = json!("batch");
        } else {
            params["model"] = json!(model);
        }
        let wait = params["timeout_s"].as_u64().unwrap_or(180) + 30;
        self.host
            .ask("host.model_json", params, Duration::from_secs(wait))
            .map(|r| r["value"].clone())
    }

    /// Starts a fetch now, or right after the job that is running. True when it started now.
    fn fetch_soon(self: &Arc<Self>) -> bool {
        self.claim(Self::fetch_job(), true, move |app| app.run_fetch(false))
    }

    fn job_done(self: &Arc<Self>) {
        *lock(&self.job) = None;
        if self.fetch_after.swap(false, Ordering::SeqCst) {
            // Another job may have taken the slot meanwhile: then this fetch waits for that one.
            self.fetch_soon();
        }
    }

    fn start_job(
        self: &Arc<Self>,
        job: Job,
        work: impl FnOnce(&Arc<App>) + Send + 'static,
    ) -> bool {
        self.claim(job, false, work)
    }

    /// Runs `work` in the job slot. When the slot is taken, `then_fetch` asks for a fetch once the running job ends,
    /// decided under the same lock the job ends with, so the ask is never lost between the two.
    fn claim(
        self: &Arc<Self>,
        job: Job,
        then_fetch: bool,
        work: impl FnOnce(&Arc<App>) + Send + 'static,
    ) -> bool {
        {
            let mut slot = lock(&self.job);
            if slot.is_some() {
                if then_fetch {
                    self.fetch_after.store(true, Ordering::SeqCst);
                }
                return false;
            }
            *slot = Some(job);
        }
        let app = self.clone();
        thread::spawn(move || {
            if catch_unwind(AssertUnwindSafe(|| work(&app))).is_err() {
                eprintln!("job panicked");
            }
            app.job_done();
        });
        true
    }

    fn set_job(&self, f: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.job).as_mut() {
            f(job);
        }
    }

    fn fetch_job() -> Job {
        Job {
            kind: "fetch".into(),
            item: None,
            done: 0,
            total: 0,
        }
    }

    fn start_fetch(self: &Arc<Self>, scheduled: bool) -> bool {
        self.start_job(Self::fetch_job(), move |app| app.run_fetch(scheduled))
    }

    fn run_fetch(&self, scheduled: bool) {
        let store = self.store();
        if scheduled {
            let mut state = store.state();
            state.last_run_date = Some(Local::now().format("%Y-%m-%d").to_string());
            let _ = store.save_state(&state);
        }
        let mut sources = store.sources();
        let mut found: Vec<Candidate> = Vec::new();
        for s in sources.iter_mut() {
            s.checked_at = Some(now());
            match fetch::candidates(s, &*self.net) {
                Ok(list) => {
                    s.error = None;
                    if let Some(last) = list.iter().filter_map(|c| c.published).max() {
                        s.last_post_at = Some(
                            last.min(Utc::now())
                                .to_rfc3339_opts(SecondsFormat::Secs, true),
                        );
                    }
                    found.extend(list);
                }
                Err(e) => s.error = Some(clip(&e, 200)),
            }
        }
        {
            let _guard = lock(&self.sources);
            let _ = store.save_sources(&merge_checked(store.sources(), &sources));
        }
        let seen: HashSet<String> = store
            .seen()
            .into_iter()
            .chain(store.items().into_iter().map(|i| i.id))
            .collect();
        let mut ids = HashSet::new();
        found.retain(|c| !seen.contains(&c.id) && ids.insert(c.id.clone()));
        let fallback = Utc::now();
        found.sort_by_key(|c| std::cmp::Reverse(c.published.unwrap_or(fallback)));
        let _ = store.mark_seen(found.iter().map(|c| c.id.clone()));
        let picked: Vec<Candidate> = found
            .into_iter()
            .take(self.cfg_num("max_shorts", 10, 1, 20) as usize)
            .collect();
        let fetched_at = now();
        for c in &picked {
            let _guard = lock(&self.items);
            let _ = store.save_item(&Item {
                id: c.id.clone(),
                source_id: c.source_id.clone(),
                url: c.url.clone(),
                site: domain(&c.url),
                original_title: c.title.clone(),
                published_at: c
                    .published
                    .map(|p| p.to_rfc3339_opts(SecondsFormat::Secs, true)),
                fetched_at: fetched_at.clone(),
                status: "queued".into(),
                ..Default::default()
            });
        }
        self.set_job(|j| j.total = picked.len());
        let mut made = 0;
        for c in picked {
            self.set_job(|j| j.item = Some(c.id.clone()));
            if self.process(&c.id, c.text).is_ok() {
                made += 1;
            }
            self.set_job(|j| j.done += 1);
        }
        if made > 0 {
            self.host
                .notify("notice.fetched", json!({ "count": made }), "info");
        }
    }

    fn process(&self, id: &str, text: Option<String>) -> Result<(), String> {
        let mut item = self.update(id, |i| {
            i.status = "working".into();
            i.error = None;
        })?;
        let store = self.store();
        let dir = store.item_dir(id);
        let lang = self.output_lang();
        let result = (|| -> Result<(), String> {
            let source_txt = dir.join("source.txt");
            let text = match text.or_else(|| {
                fs::read_to_string(&source_txt)
                    .ok()
                    .filter(|t| !t.trim().is_empty())
            }) {
                Some(t) => t,
                None => {
                    let page = (self.net)(&item.url).map_err(|e| {
                        eprintln!("fetch {}: {e}", item.url);
                        "error.fetch".to_string()
                    })?;
                    let (title, text) = fetch::extract(&page.body);
                    if item.original_title.is_empty() {
                        item.original_title = title;
                    }
                    text
                }
            };
            if text.chars().count() < 200 {
                return Err("error.too_short".into());
            }
            fs::write(&source_txt, &text).map_err(|e| e.to_string())?;
            let model = self.cfg("model").as_str().unwrap_or("auto").to_string();
            let input = json!({ "url": item.url, "site": item.site, "title": item.original_title, "published_at": item.published_at, "text": text });
            let draft = generate::generate(&self.host, &model, &lang, input).map_err(|e| {
                eprintln!("model {}: {e}", item.url);
                if e.starts_with("error.") {
                    e
                } else {
                    "error.model".to_string()
                }
            })?;
            item.title = draft.title;
            item.summary = draft.summary;
            item.article = draft.article;
            item.scenes = draft.scenes;
            item.voiced = tts::narrate(
                &self.host,
                &dir,
                &mut item.scenes,
                &lang,
                self.cfg("voice").as_bool().unwrap_or(true),
            );
            Ok(())
        })();
        self.update(id, |i| match &result {
            Ok(()) => {
                i.status = "ready".into();
                i.error = None;
                i.lang = lang.clone();
                i.original_title = item.original_title.clone();
                i.title = item.title.clone();
                i.summary = item.summary.clone();
                i.article = item.article.clone();
                i.scenes = item.scenes.clone();
                i.voiced = item.voiced;
                i.video_path = None;
            }
            Err(e) => {
                i.status = "failed".into();
                i.error = Some(e.clone());
            }
        })?;
        result
    }

    fn item(&self, id: &str) -> Rpc {
        let store = self.store();
        let item = store.item(id).ok_or(user("error.not_found"))?;
        let env = self.env();
        let dir = store.item_dir(id);
        let scenes: Vec<Value> = item
            .scenes
            .iter()
            .enumerate()
            .map(|(n, s)| {
                let ctx = Ctx { index: n, count: item.scenes.len(), duration_ms: s.duration_ms, lang: &item.lang, site: &item.site };
                let audio = (item.voiced && tts::audio_path(&dir, n).exists()).then(|| format!("{}/audio/{}/{n}.mp3", env.page_base, item.id));
                json!({ "svg": render(s, &ctx, Mode::Animated), "duration_ms": s.duration_ms, "audio": audio, "narration": s.narration, "heading": s.diagram.heading })
            })
            .collect();
        let retention = self.cfg_num("retention_days", 90, 7, 365);
        Ok(json!({
            "id": item.id, "title": item.display_title(), "original_title": item.original_title, "url": item.url, "site": item.site,
            "status": item.status, "error": item.error, "lang": item.lang, "summary": item.summary, "article_html": markdown(&item.article),
            "published_at": item.published_at, "fetched_at": item.fetched_at, "saved": item.saved_at.is_some(), "saved_path": item.saved_path,
            "expires_in_days": expires_in_days(&item, retention, Utc::now()), "voiced": item.voiced, "duration_ms": item.total_ms(),
            "video": item.video_path.as_ref().map(|_| format!("{}/video/{}.mp4", env.page_base, item.id)), "video_path": item.video_path,
            "scenes": scenes, "poster": Self::thumb(&item),
        }))
    }

    fn save(&self, id: &str) -> Result<(String, String), (i64, String)> {
        let item = self.store().item(id).ok_or(user("error.not_found"))?;
        if item.status != "ready" {
            return Err(user("error.not_ready"));
        }
        let vault_name = self
            .cfg("save_vault")
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or("default")
            .to_string();
        let vault = self
            .env()
            .vaults
            .get(&vault_name)
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .ok_or(user("error.no_vault"))?;
        let dir = vault.join("daily_article");
        let date: String = item
            .published_at
            .as_deref()
            .unwrap_or(&item.fetched_at)
            .chars()
            .take(10)
            .collect();
        let path = match item.saved_path.as_deref().map(Path::new) {
            Some(p) if p.starts_with(&dir) => p.to_path_buf(),
            _ => {
                let name = Some(slug(&item.title))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| item.id.clone());
                dir.join(format!("{date}-{name}.md"))
            }
        };
        let saved_at = now();
        let mut md = format!(
            "---\ntitle: {}\nsource: {}\nsite: {}\npublished: {date}\nlang: {}\nsaved: {saved_at}\nplugin: daily_article\n---\n\n# {}\n\n",
            yaml(&item.title),
            item.url,
            item.site,
            item.lang,
            item.title
        );
        for line in &item.summary {
            md.push_str(&format!("- {line}\n"));
        }
        md.push_str(&format!(
            "\n{}\n\n## {}\n\n",
            item.article.trim(),
            self.message(&item.lang, "vault.script")
        ));
        for (n, s) in item.scenes.iter().enumerate() {
            md.push_str(&format!(
                "{}. **{}** — {}\n",
                n + 1,
                s.diagram.heading,
                s.narration
            ));
        }
        write_atomic(&path, md.as_bytes()).map_err(|e| (-32603, e))?;
        let path_str = path.to_string_lossy().to_string();
        self.update(id, |i| {
            i.saved_at = Some(saved_at.clone());
            i.saved_path = Some(path_str.clone());
        })
        .map_err(|e| (-32603, e))?;
        Ok((saved_at, path_str))
    }

    fn start_export(self: &Arc<Self>, id: &str) -> Rpc {
        let item = self.store().item(id).ok_or(user("error.not_found"))?;
        if item.status != "ready" {
            return Err(user("error.not_ready"));
        }
        if !self.tools()["ffmpeg"].as_bool().unwrap_or(false) {
            *lock(&self.tools) = None;
            return Err(user("error.no_ffmpeg"));
        }
        self.save(id)?;
        let target = id.to_string();
        let job = Job {
            kind: "export".into(),
            item: Some(target.clone()),
            done: 0,
            total: export::frame_count(&item),
        };
        Ok(json!({ "started": self.start_job(job, move |app| {
            match app.export(&target) {
                Ok(title) => app.host.notify("notice.exported", json!({ "title": title }), "info"),
                Err(e) => {
                    eprintln!("export {target}: {e}");
                    app.host.notify("notice.export_failed", json!({}), "error");
                }
            }
        }) }))
    }

    fn export(&self, id: &str) -> Result<String, String> {
        let store = self.store();
        let item = store.item(id).ok_or("error.not_found")?;
        let md = PathBuf::from(item.saved_path.as_deref().ok_or("error.not_ready")?);
        let dir = store.item_dir(id);
        let frames = dir.join("frames");
        let _ = fs::remove_dir_all(&frames);
        let result = export::render_frames(&item, &frames, &|done, total| {
            self.set_job(|j| {
                j.done = done;
                j.total = total;
            })
        })
        .and_then(|_| export::encode(&self.host, &item, &dir, &frames, &md.with_extension("mp4")));
        let _ = fs::remove_dir_all(&frames);
        let _ = fs::remove_file(dir.join("audio.txt"));
        result?;
        let video = md.with_extension("mp4").to_string_lossy().to_string();
        self.update(id, |i| i.video_path = Some(video))?;
        Ok(item.title)
    }

    fn page(&self, path: &str) -> Value {
        let store = self.store();
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let file = match parts.as_slice() {
            ["audio", id, name] if valid_id(id) => name
                .strip_suffix(".mp3")
                .and_then(|n| n.parse::<usize>().ok())
                .map(|n| (tts::audio_path(&store.item_dir(id), n), "audio/mpeg")),
            ["video", name] => name
                .strip_suffix(".mp4")
                .filter(|id| valid_id(id))
                .and_then(|id| store.item(id))
                .and_then(|i| i.video_path)
                .map(|p| (PathBuf::from(p), "video/mp4")),
            _ => None,
        };
        match file {
            Some((p, ty)) if p.is_file() => json!({ "status": 200, "content_type": ty, "file": p }),
            _ => Value::Null,
        }
    }

    fn tick(self: &Arc<Self>) {
        let store = self.store();
        let due = lock(&self.purged).is_none_or(|t| t.elapsed() > Duration::from_secs(3600));
        if due {
            *lock(&self.purged) = Some(Instant::now());
            let _guard = lock(&self.items);
            store.purge(self.cfg_num("retention_days", 90, 7, 365), Utc::now());
        }
        let today = Local::now().format("%Y-%m-%d").to_string();
        if store.state().last_run_date.as_deref() == Some(today.as_str())
            || store.sources().is_empty()
        {
            return;
        }
        let at = self
            .cfg("daily_time")
            .as_str()
            .and_then(|t| NaiveTime::parse_from_str(t, "%H:%M").ok());
        if Local::now().time()
            >= at.unwrap_or_else(|| NaiveTime::from_hms_opt(7, 30, 0).expect("valid time"))
        {
            self.start_fetch(true);
        }
    }
}

/// The blog list for the screen: each blog with whether it has had no new post for over 180 days.
fn sources_view(sources: &[Source], now: DateTime<Utc>) -> Vec<Value> {
    sources
        .iter()
        .map(|s| {
            let mut v = json!(s);
            v["dormant"] = json!(discover::resting(s.last_post_at.as_deref(), now));
            v
        })
        .collect()
}

/// Blogs for the chosen picks in their order, leaving out those already followed or chosen twice.
fn picked_sources(chosen: &[&Pick], following: &[Source]) -> Vec<Source> {
    let mut out: Vec<Source> = Vec::new();
    for p in chosen {
        let known: Vec<Source> = following.iter().chain(&out).cloned().collect();
        if discover::followed(p, &known) {
            continue;
        }
        out.push(Source {
            id: url_id(&p.url),
            url: p.url.clone(),
            kind: "blog".into(),
            feed_url: Some(p.feed_url.clone()),
            title: if p.title.is_empty() {
                p.name.clone()
            } else {
                p.title.clone()
            },
            added_at: now(),
            checked_at: None,
            error: None,
            last_post_at: p.last_post_at.clone(),
        });
    }
    out
}

/// The list as it is now, with what a fetch learned about the blogs it read. Blogs added or removed while it ran stay so.
fn merge_checked(current: Vec<Source>, checked: &[Source]) -> Vec<Source> {
    current
        .into_iter()
        .map(|mut s| {
            if let Some(c) = checked.iter().find(|c| c.id == s.id) {
                s.checked_at = c.checked_at.clone();
                s.error = c.error.clone();
                s.last_post_at = c.last_post_at.clone();
            }
            s
        })
        .collect()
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

    #[test]
    fn markdown_drops_raw_html_images_and_unsafe_links() {
        let html = markdown(
            "# T\n\n<script>alert(1)</script>\n\n[ok](https://a.dev) [bad](javascript:alert(1)) ![img](https://x/y.png)",
        );
        assert!(html.contains("<h1>T</h1>"));
        assert!(!html.contains("<script>"));
        assert!(html.contains(r#"<a href="https://a.dev">ok</a>"#));
        assert!(!html.contains("javascript:") && !html.contains("<img"));
        assert_eq!(yaml("a \"b\"\n"), r#""a \"b\" ""#);
    }

    fn temp() -> PathBuf {
        let tag = format!("{:?}{:?}", Instant::now(), thread::current().id());
        let dir = std::env::temp_dir().join(format!("daily-article-app-{}", url_id(&tag)));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An app on its own data folder, offline, with a model that does not answer.
    fn app_in(dir: &Path) -> Arc<App> {
        let mut app = App::new();
        app.net = Arc::new(|url: &str| Err(format!("{url}: offline")));
        app.probe = app.net.clone();
        app.ai = Some(Arc::new(|_| Err("no model".into())));
        let app = Arc::new(app);
        app.activate(&json!({ "data_dir": dir, "dir": dir, "config": { "max_shorts": 10 } }))
            .unwrap();
        app
    }

    fn pick(n: usize) -> Pick {
        let feed = format!("https://b{n}.dev/feed");
        Pick {
            id: url_id(&feed),
            name: format!("B{n}"),
            url: format!("https://b{n}.dev/"),
            title: format!("Blog {n}"),
            last_post_at: Some(now()),
            per_day: Some(0.5),
            posts: 3,
            feed_url: feed,
            ..Default::default()
        }
    }

    /// A finished search with `n` picks in kv; returns their ids.
    fn searched(app: &App, n: usize) -> Vec<String> {
        let d = Discovery {
            interest: "agents".into(),
            picks: (0..n).map(pick).collect(),
            ..Default::default()
        };
        app.store().put("discover", &d).unwrap();
        d.picks.iter().map(|p| p.id.clone()).collect()
    }

    fn wait(what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < end, "timed out: {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn kind(app: &App) -> Option<String> {
        lock(&app.job).as_ref().map(|j| j.kind.clone())
    }

    /// Pairwise over the job that runs · whether a search runs · what the person does · how many picks or blogs
    /// (scripts/pairwise.mjs of the developer role).
    #[test]
    fn overlapping_jobs() {
        let rows = [
            ("none", false, "discover", 0),
            ("none", true, "add_sources", 1),
            ("fetch", false, "add_sources", 3),
            ("fetch", true, "fetch_now", 0),
            ("export", false, "add_sources", 0),
            ("export", true, "discover", 3),
            ("none", false, "fetch_now", 1),
            ("fetch", false, "discover", 1),
            ("export", false, "fetch_now", 1),
            ("none", false, "fetch_now", 3),
        ];
        for (job, hunting, action, n) in rows {
            let case = format!("{job} {hunting} {action} {n}");
            let dir = temp();
            let app = app_in(&dir);
            let ids = searched(&app, 3);
            if action == "fetch_now" {
                let picks: Vec<Pick> = (0..n).map(pick).collect();
                let chosen: Vec<&Pick> = picks.iter().collect();
                app.store()
                    .save_sources(&picked_sources(&chosen, &[]))
                    .unwrap();
            }
            if job != "none" {
                *lock(&app.job) = Some(Job {
                    kind: job.into(),
                    item: None,
                    done: 0,
                    total: 0,
                });
            }
            if hunting {
                *lock(&app.hunt) = Some(Hunt {
                    stage: "verify",
                    done: 1,
                    total: 5,
                });
            }
            let fetched = || app.store().sources().iter().all(|s| s.checked_at.is_some());
            match action {
                "discover" => {
                    let r = app.call("discover", &json!({ "interest": "AI agents" }));
                    if hunting {
                        assert_eq!(
                            r.unwrap_err().1,
                            "error.busy",
                            "{case}: one search at a time"
                        );
                    } else {
                        assert_eq!(
                            r.unwrap()["started"],
                            true,
                            "{case}: a search runs whatever job runs"
                        );
                        wait("search", || lock(&app.hunt).is_none());
                        let d: Option<Discovery> = app.store().get("discover");
                        assert_eq!(
                            d.unwrap().error.as_deref(),
                            Some("error.discover_model"),
                            "{case}"
                        );
                        assert_eq!(
                            app.store().get::<String>("discover_interest"),
                            "AI agents",
                            "{case}"
                        );
                    }
                    assert_eq!(
                        kind(&app),
                        (job != "none").then(|| job.to_string()),
                        "{case}: the job is untouched"
                    );
                }
                "add_sources" => {
                    let r = app.call("add_sources", &json!({ "ids": ids[..n] }));
                    if n == 0 {
                        assert_eq!(r.unwrap_err().1, "error.none_picked", "{case}");
                        assert!(!app.fetch_after.load(Ordering::SeqCst), "{case}");
                    } else {
                        let r = r.unwrap();
                        assert_eq!(r["added"], n, "{case}");
                        assert_eq!(app.store().sources().len(), n, "{case}");
                        if job == "none" {
                            assert_eq!(r["fetch"], "started", "{case}");
                        } else {
                            assert_eq!(r["fetch"], "queued", "{case}");
                            assert!(!fetched(), "{case}: nothing is fetched while the job runs");
                            app.job_done();
                        }
                        wait("fetch", fetched);
                        assert!(!app.fetch_after.load(Ordering::SeqCst), "{case}: one fetch");
                    }
                }
                _ => {
                    let r = app.call("fetch_now", &json!({})).unwrap();
                    assert_eq!(r["started"], job == "none", "{case}");
                    if job == "none" {
                        wait("fetch", fetched);
                    } else {
                        assert!(
                            !app.fetch_after.load(Ordering::SeqCst),
                            "{case}: fetch now does not wait"
                        );
                    }
                }
            }
            if job != "none" && kind(&app).as_deref() == Some(job) {
                *lock(&app.job) = None;
            }
            if hunting {
                *lock(&app.hunt) = None;
            }
            wait("idle", || {
                lock(&app.job).is_none() && lock(&app.hunt).is_none()
            });
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn picks_are_added_once_and_the_screen_hides_them() {
        let dir = temp();
        let app = app_in(&dir);
        let ids = searched(&app, 3);
        *lock(&app.job) = Some(Job {
            kind: "export".into(),
            item: None,
            done: 0,
            total: 0,
        });
        let r = app
            .call("add_sources", &json!({ "ids": [ids[0], ids[2], ids[2]] }))
            .unwrap();
        assert_eq!(
            (r["added"].as_u64(), r["fetch"].as_str()),
            (Some(2), Some("queued"))
        );
        let again = app
            .call("add_sources", &json!({ "ids": [ids[0], ids[2]] }))
            .unwrap();
        assert_eq!(
            (again["added"].as_u64(), again["fetch"].as_str()),
            (Some(0), Some("none")),
            "adding twice adds nothing"
        );
        let titles: Vec<String> = app.store().sources().into_iter().map(|s| s.title).collect();
        assert_eq!(titles, ["Blog 0", "Blog 2"]);
        let source = &app.store().sources()[0];
        assert_eq!(
            (source.kind.as_str(), source.feed_url.as_deref()),
            ("blog", Some("https://b0.dev/feed"))
        );
        assert_eq!(
            source.last_post_at,
            pick(0).last_post_at,
            "the date seen by the search is kept"
        );
        assert_eq!(
            app.call("add_sources", &json!({ "ids": ["0123456789abcdef"] }))
                .unwrap_err()
                .1,
            "error.discover_gone"
        );
        assert_eq!(
            app.call("discover", &json!({ "interest": "  " }))
                .unwrap_err()
                .1,
            "error.no_interest"
        );

        let store = app.store();
        let view = app.discover_view(&store, &store.sources(), Utc::now());
        let left: Vec<&str> = view["result"]["picks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["title"].as_str().unwrap())
            .collect();
        assert_eq!(left, ["Blog 1"], "followed blogs are not candidates");
        assert_eq!(
            (
                view["result"]["picks"][0]["checked"].as_bool(),
                view["max_shorts"].as_i64()
            ),
            (Some(true), Some(10))
        );
        *lock(&app.job) = None;
        app.fetch_after.store(false, Ordering::SeqCst);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fetch_keeps_the_newest_post_date_and_the_list_changed_meanwhile() {
        let dir = temp();
        let mut app = App::new();
        let feed = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Q</title><link>https://q.dev/</link>
            <item><title>Old</title><link>https://q.dev/old</link><pubDate>Mon, 01 Jun 2026 00:00:00 GMT</pubDate></item>
            <item><title>Older</title><link>https://q.dev/older</link><pubDate>Fri, 01 May 2026 00:00:00 GMT</pubDate></item></channel></rss>"#;
        app.net = Arc::new(crate::fetch::tests::web(&[(
            "https://q.dev/feed",
            "application/rss+xml",
            feed,
        )]));
        let app = Arc::new(app);
        app.activate(&json!({ "data_dir": dir, "dir": dir, "config": {} }))
            .unwrap();
        let mut q = picked_sources(
            &[&Pick {
                feed_url: "https://q.dev/feed".into(),
                url: "https://q.dev/".into(),
                title: "Q".into(),
                ..Default::default()
            }],
            &[],
        );
        q[0].last_post_at = None;
        app.store().save_sources(&q).unwrap();
        app.store()
            .mark_seen(["https://q.dev/old", "https://q.dev/older"].map(url_id))
            .unwrap();
        app.run_fetch(false);
        let s = &app.store().sources()[0];
        assert_eq!(s.last_post_at.as_deref(), Some("2026-06-01T00:00:00Z"));
        assert!(s.checked_at.is_some() && s.error.is_none());
        let now = parse("2026-12-23T00:00:00Z");
        assert_eq!(
            sources_view(&app.store().sources(), now)[0]["dormant"],
            true,
            "over 180 days"
        );
        assert_eq!(
            sources_view(&app.store().sources(), parse("2026-07-01T00:00:00Z"))[0]["dormant"],
            false
        );

        // What a fetch read is merged into the list as it is now.
        let mut read = app.store().sources();
        read[0].error = Some("timeout".into());
        let added = picked_sources(&[&pick(7)], &[]);
        let current: Vec<Source> = app
            .store()
            .sources()
            .into_iter()
            .chain(added.clone())
            .collect();
        let merged = merge_checked(current.clone(), &read);
        assert_eq!(merged.len(), 2, "a blog added meanwhile stays");
        assert_eq!(merged[0].error.as_deref(), Some("timeout"));
        assert_eq!(
            merge_checked(merged.clone(), &read),
            merged,
            "merging twice changes nothing"
        );
        assert!(
            merge_checked(added.clone(), &read)
                .iter()
                .all(|s| s.error.is_none()),
            "a blog removed meanwhile does not come back"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn parse(s: &str) -> DateTime<Utc> {
        crate::store::parse_time(s).unwrap()
    }

    #[test]
    fn property_sources_survive_kv_whatever_version_wrote_them() {
        let old = r#"{"id":"a","url":"https://a.dev","kind":"blog","feed_url":null,"title":"A","added_at":"2026-12-01T00:00:00Z","checked_at":null,"error":null}"#;
        let s: Source = serde_json::from_str(old).unwrap();
        assert_eq!(s.last_post_at, None, "0.2.x rows read");
        for p in (0..20).map(pick) {
            let src = picked_sources(&[&p], &[]).remove(0);
            let back: Source = serde_json::from_str(&serde_json::to_string(&src).unwrap()).unwrap();
            assert_eq!(
                serde_json::to_value(&back).unwrap(),
                serde_json::to_value(&src).unwrap()
            );
            assert!(
                picked_sources(&[&p], std::slice::from_ref(&src)).is_empty(),
                "a picked blog is never picked again"
            );
        }
    }
}
