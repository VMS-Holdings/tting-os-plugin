use crate::discover::{self, Research};
use crate::export;
use crate::fetch::{self, Candidate, Reach};
use crate::generate;
use crate::host::Host;
use crate::scene::{Ctx, Mode, render};
use crate::store::{Item, Store, expires_in_days, now, parse_time, valid_id, write_atomic};
use crate::text::{clip, domain, slug};
use crate::tts;
use chrono::{Local, NaiveTime, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const LANGS: [&str; 7] = ["en", "ja", "zh-Hans", "ko", "es", "fr", "pt-BR"];
const METHODS: [&str; 12] = [
    "overview",
    "find_sources",
    "add_sources",
    "close_research",
    "add_source",
    "remove_source",
    "fetch_now",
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
    /// For `research`: `ask`, `check` or `rank`.
    #[serde(skip_serializing_if = "Option::is_none")]
    step: Option<String>,
    done: usize,
    total: usize,
}

impl Job {
    fn new(kind: &str, item: Option<String>, total: usize) -> Self {
        Job {
            kind: kind.into(),
            item,
            step: None,
            done: 0,
            total,
        }
    }
}

pub struct App {
    pub host: Host,
    env: RwLock<Env>,
    job: Mutex<Option<Job>>,
    tools: Mutex<Option<(Instant, Value)>>,
    purged: Mutex<Option<Instant>>,
    items: Mutex<()>,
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
            tools: Mutex::new(None),
            purged: Mutex::new(None),
            items: Mutex::new(()),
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
            "find_sources" => self.find_sources(args["interests"].as_str().unwrap_or_default()),
            "add_sources" => self.add_sources(&args["ids"]),
            "close_research" => {
                self.store().save_research(None).map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            "add_source" => self.add_source(args["url"].as_str().unwrap_or_default()),
            "remove_source" => {
                let store = self.store();
                let sources: Vec<_> = store.sources().into_iter().filter(|s| s.id != id).collect();
                store.save_sources(&sources).map_err(|e| (-32603, e))?;
                Ok(Value::Null)
            }
            "fetch_now" => Ok(json!({ "started": self.start_fetch(false) })),
            "item" => self.item(id),
            "save" => self
                .save(id)
                .map(|(at, path)| json!({ "saved_at": at, "path": path })),
            "export" => self.start_export(id),
            "regenerate" => {
                self.store().item(id).ok_or(user("error.not_found"))?;
                let target = id.to_string();
                let job = Job::new("regenerate", Some(target.clone()), 1);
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
        let sources: Vec<Value> = store
            .sources()
            .iter()
            .map(|s| {
                let mut v = json!(s);
                v["stale"] = json!(
                    s.latest_at
                        .as_deref()
                        .and_then(parse_time)
                        .is_some_and(|at| (now - at).num_days() > discover::STALE_DAYS)
                );
                v
            })
            .collect();
        json!({
            "sources": sources, "items": items, "job": lock(&self.job).clone(), "lang": self.output_lang(), "tools": self.tools(),
            "interests": store.interests(), "research": store.research(),
            "max_shorts": self.cfg_num("max_shorts", 10, 1, 20), "stale_days": discover::STALE_DAYS,
        })
    }

    /// Looks for blogs that match what the person wrote. One job at a time: while a fetch or an export runs,
    /// the search does not start.
    fn find_sources(self: &Arc<Self>, interests: &str) -> Rpc {
        let interests = clip(interests.trim(), discover::INTERESTS_MAX);
        if interests.is_empty() {
            return Err(user("error.no_interests"));
        }
        let store = self.store();
        store.save_interests(&interests).map_err(|e| (-32603, e))?;
        let mut job = Job::new("research", None, 0);
        job.step = Some("ask".into());
        let started = self.start_job(job, move |app| {
            let store = app.store();
            let _ = store.save_research(None);
            let sources = store.sources();
            let lang = app.output_lang();
            let model = app.cfg("model").as_str().unwrap_or("auto").to_string();
            let ask = |system: String, input: Value, schema: Value| {
                app.model_json(&model, system, input, schema)
            };
            let input = discover::Input {
                interests: &interests,
                lang: &lang,
                max_shorts: app.cfg_num("max_shorts", 10, 1, 20),
                sources: &sources,
                reach: Reach::Public,
                now: Utc::now(),
            };
            let result = discover::run(&ask, &input, &|step, done, total| {
                app.set_job(|j| {
                    j.step = Some(step.into());
                    j.done = done;
                    j.total = total;
                })
            })
            .unwrap_or_else(|e| Research::failed(&interests, &e));
            let _ = store.save_research(Some(&result));
        });
        if !started {
            return Err(user("error.busy"));
        }
        Ok(json!({ "started": true }))
    }

    fn model_json(
        &self,
        model: &str,
        system: String,
        input: Value,
        schema: Value,
    ) -> Result<Value, String> {
        let mut params = json!({ "system": system, "input": input.to_string(), "schema": schema, "timeout_s": discover::MODEL_TIMEOUT_S });
        if model.is_empty() || model == "auto" {
            params["role"] = json!("batch");
        } else {
            params["model"] = json!(model);
        }
        let reply = self.host.ask(
            "host.model_json",
            params,
            Duration::from_secs(discover::MODEL_TIMEOUT_S + 30),
        )?;
        Ok(reply["value"].clone())
    }

    /// Adds the feeds the person ticked, closes the search and fetches once. Only feeds from the last search can
    /// be added: the plugin read each of them itself.
    fn add_sources(self: &Arc<Self>, ids: &Value) -> Rpc {
        let ids: HashSet<&str> = ids
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let store = self.store();
        let Some(mut research) = store.research() else {
            return Err(user("error.none_picked"));
        };
        let mut sources = store.sources();
        let added = discover::take_picked(&mut research, &ids, &mut sources);
        if added == 0 {
            return Err(user("error.none_picked"));
        }
        store.save_sources(&sources).map_err(|e| (-32603, e))?;
        store.save_research(None).map_err(|e| (-32603, e))?;
        Ok(json!({ "added": added, "started": self.start_fetch(false) }))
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
        let mut sources = store.sources();
        if let Some(s) = sources.iter().find(|s| s.url == url) {
            return Ok(json!(s));
        }
        let source = fetch::detect(url).map_err(|e| {
            eprintln!("detect {url}: {e}");
            user("error.fetch")
        })?;
        sources.push(source.clone());
        store.save_sources(&sources).map_err(|e| (-32603, e))?;
        self.start_fetch(false);
        Ok(json!(source))
    }

    fn start_job(
        self: &Arc<Self>,
        job: Job,
        work: impl FnOnce(&Arc<App>) + Send + 'static,
    ) -> bool {
        {
            let mut slot = lock(&self.job);
            if slot.is_some() {
                return false;
            }
            *slot = Some(job);
        }
        let app = self.clone();
        thread::spawn(move || {
            if catch_unwind(AssertUnwindSafe(|| work(&app))).is_err() {
                eprintln!("job panicked");
            }
            *lock(&app.job) = None;
        });
        true
    }

    fn set_job(&self, f: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.job).as_mut() {
            f(job);
        }
    }

    fn start_fetch(self: &Arc<Self>, scheduled: bool) -> bool {
        self.start_job(Job::new("fetch", None, 0), move |app| {
            app.run_fetch(scheduled)
        })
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
            match fetch::candidates(s) {
                Ok(list) => {
                    s.error = None;
                    if let Some(latest) = list.iter().filter_map(|c| c.published).max() {
                        s.latest_at = Some(latest.to_rfc3339_opts(SecondsFormat::Secs, true));
                    }
                    found.extend(list);
                }
                Err(e) => s.error = Some(clip(&e, 200)),
            }
        }
        let _ = store.save_sources(&sources);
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
                    let page = fetch::get(&item.url).map_err(|e| {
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
        let job = Job::new("export", Some(target.clone()), export::frame_count(&item));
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
}
