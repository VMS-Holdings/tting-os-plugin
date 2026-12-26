//! The running plugin: what every section can reach, and which section answers a call.
use crate::calc::Pricing;
use crate::db;
use crate::fx::{self, Fx};
use crate::host::Host;
use crate::net::{Http, Real};
use crate::rpc::{Fault, NOT_FOUND, Out, Rpc, USER_ERROR, lock, must, opt, user};
use crate::text::Texts;
use crate::{base, buyers, collect, inquiries, jobs, pool, sell};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

#[derive(Default, Clone)]
pub struct Env {
    pub db: PathBuf,
    pub data: PathBuf,
    pub lang: String,
    pub config: Value,
    pub texts: Texts,
}

pub struct App {
    pub host: Host,
    pub http: Box<dyn Http>,
    /// A shop's token and when to make a new one, by shop.
    pub tokens: Mutex<HashMap<String, (String, Instant)>>,
    env: Mutex<Env>,
    busy: Mutex<HashSet<String>>,
}

/// Holds a name while the work runs, so the same work is not started twice.
pub struct Busy<'a>(&'a App, String);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        lock(&self.0.busy).remove(&self.1);
    }
}

pub const METHODS: &[(&str, &[&str])] = &[
    ("base", base::METHODS),
    ("collect", collect::METHODS),
    ("pool", pool::METHODS),
    ("sell", sell::METHODS),
    ("buyers", buyers::METHODS),
    ("inquiries", inquiries::METHODS),
];

impl App {
    pub fn new(http: Box<dyn Http>) -> Arc<Self> {
        Arc::new(App {
            host: Host::new(),
            http,
            tokens: Mutex::default(),
            env: Mutex::default(),
            busy: Mutex::default(),
        })
    }

    /// For the MCP server: the same data, no app to ask.
    pub fn alone(data: PathBuf, dir: &Path) -> Arc<Self> {
        let app = App::new(Box::new(Real));
        {
            let mut e = lock(&app.env);
            e.db = db::db_path(&data, None);
            e.data = data;
            e.lang = "en".into();
            e.texts = Texts::load(dir);
        }
        app
    }

    #[cfg(test)]
    pub fn test(http: Box<dyn Http>) -> Arc<Self> {
        let app = App::new(http);
        let data = std::env::temp_dir().join(format!("shop-test-{}", crate::util::new_id()));
        {
            let mut e = lock(&app.env);
            e.db = data.join("shop.sqlite");
            e.data = data;
            e.lang = "ko".into();
            e.texts = Texts::load(Path::new(env!("CARGO_MANIFEST_DIR")));
        }
        base::first_run(&app).unwrap();
        app
    }

    #[cfg(test)]
    pub fn speak(&self, lang: &str) {
        lock(&self.env).lang = lang.into();
    }

    pub fn env(&self) -> Env {
        lock(&self.env).clone()
    }

    pub fn db(&self) -> Out<Connection> {
        let path = lock(&self.env).db.clone();
        Ok(db::open(&path)?)
    }

    pub fn lang(&self) -> String {
        lock(&self.env).lang.clone()
    }

    pub fn t(&self, key: &str, vars: &[(&str, String)]) -> String {
        let e = self.env();
        e.texts.t(&e.lang, key, vars)
    }

    pub fn data(&self) -> PathBuf {
        lock(&self.env).data.clone()
    }

    pub fn model(&self) -> String {
        lock(&self.env).config["model"]
            .as_str()
            .unwrap_or("auto")
            .to_string()
    }

    pub fn base(&self, c: &Connection) -> Out<String> {
        Ok(db::setting(c, "base")?
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| fx::of_lang(&self.lang()).into()))
    }

    pub fn fx(&self, c: &Connection) -> Out<Fx> {
        Ok(Fx::load(c, &self.base(c)?)?)
    }

    pub fn pricing(&self, c: &Connection) -> Out<Pricing> {
        Ok(Pricing::read(&db::setting(c, "price")?, &self.base(c)?))
    }

    pub fn hold(&self, name: &str) -> Option<Busy<'_>> {
        lock(&self.busy)
            .insert(name.to_string())
            .then(|| Busy(self, name.to_string()))
    }

    pub fn is_busy(&self, name: &str) -> bool {
        lock(&self.busy).contains(name)
    }

    /// A file the person will save: `(path for the server, name the app takes)`.
    pub fn out_file(&self, name: &str) -> Out<(PathBuf, String)> {
        let clean: String = name
            .chars()
            .map(|c| {
                if c.is_control() || "/\\:*?\"<>|".contains(c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let rel = format!("tmp/export/{}/{clean}", crate::util::new_id());
        let path = self.data().join(&rel);
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        Ok((path, rel))
    }

    /// A file the app put in our folder. Any other path is refused.
    pub fn in_file(&self, path: &str) -> Out<PathBuf> {
        let root = self.data().canonicalize()?;
        let file = PathBuf::from(path)
            .canonicalize()
            .map_err(|_| user("error.file"))?;
        if file.starts_with(&root) && file.is_file() {
            Ok(file)
        } else {
            Err(user("error.file"))
        }
    }

    /// The table of a spreadsheet the app put in our folder. Shops' files hold names and addresses, so the copy goes once read;
    /// it stays only while its password is being asked for.
    pub fn table(&self, args: &Value) -> Out<crate::sheet::Table> {
        let path = self.in_file(&must(args, "path")?)?;
        let read = crate::sheet::read(&path, opt(args, "password").as_deref());
        if !matches!(&read, Err(e) if e == "error.file_password") {
            let _ = std::fs::remove_file(&path);
        }
        read.map_err(user)
    }

    /// Clears what is done with: files handed to the app an hour ago, and pictures of products never saved.
    pub fn sweep(&self) {
        let hour = std::time::Duration::from_secs(60 * 60);
        for (dir, age) in [("tmp/export", hour), ("drops", hour * 24)] {
            for f in std::fs::read_dir(self.data().join(dir)).into_iter().flatten().flatten() {
                let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > age);
                if old {
                    let _ = if f.path().is_dir() { std::fs::remove_dir_all(f.path()) } else { std::fs::remove_file(f.path()) };
                }
            }
        }
    }

    fn activate(self: &Arc<Self>, h: &Value) -> Rpc {
        {
            let mut e = lock(&self.env);
            let dir = h["dir"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or_else(crate::plugin_dir);
            e.data = PathBuf::from(
                h["data_dir"]
                    .as_str()
                    .ok_or(Fault(-32602, "host.data_dir is required".into()))?,
            );
            e.db = db::db_path(&e.data, h["db_path"].as_str());
            e.lang = h["lang"].as_str().unwrap_or("en").into();
            e.config = h["config"].clone();
            e.texts = Texts::load(&dir);
        }
        let _ = std::fs::remove_dir_all(self.data().join("tmp"));
        self.sweep();
        base::first_run(self)?;
        base::settle(self);
        let methods: Vec<String> = METHODS
            .iter()
            .flat_map(|(s, m)| m.iter().map(move |m| format!("{s}.{m}")))
            .collect();
        Ok(json!({ "methods": methods, "tick": true, "page": false, "events": false }))
    }

    pub fn call(self: &Arc<Self>, name: &str, args: &Value) -> Rpc {
        let missing = || Fault(NOT_FOUND, format!("method not found: {name}"));
        let (section, m) = name.split_once('.').ok_or_else(missing)?;
        if !METHODS
            .iter()
            .any(|(s, list)| *s == section && list.contains(&m))
        {
            return Err(missing());
        }
        match section {
            "base" => base::call(self, m, args),
            "collect" => collect::call(self, m, args),
            "pool" => pool::call(self, m, args),
            "sell" => sell::call(self, m, args),
            "buyers" => buyers::call(self, m, args),
            _ => inquiries::call(self, m, args),
        }
    }

    pub fn handle(self: &Arc<Self>, method: &str, p: &Value) -> Rpc {
        match method {
            "activate" => self.activate(&p["host"]),
            "call" => self.call(p["method"].as_str().unwrap_or_default(), &p["args"]),
            "tick" => {
                jobs::tick(self);
                Ok(Value::Null)
            }
            "config_changed" => {
                lock(&self.env).config = p["config"].clone();
                Ok(Value::Null)
            }
            "lang_changed" => {
                lock(&self.env).lang = p["lang"].as_str().unwrap_or("en").into();
                Ok(Value::Null)
            }
            "page" => Ok(Value::Null),
            _ => Err(Fault(NOT_FOUND, format!("method not found: {method}"))),
        }
    }
}

fn response(id: Value, result: Rpc) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(Fault(code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    }
}

pub fn serve() {
    let app = App::new(Box::new(Real));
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
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                app.handle(&method, &msg["params"])
            }))
            .unwrap_or_else(|_| Err(Fault(USER_ERROR, "error.failed".into())));
            if let Some(id) = msg.get("id") {
                app.host.send(&response(id.clone(), result));
            }
        });
    }
}
