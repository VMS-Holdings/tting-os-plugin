//! hello: the smallest tting-task-manager plugin. No argument: line-delimited JSON-RPC with the host on stdin/stdout.
//! `mcp`: standalone stdio MCP server that reads only `<data>/settings.json`.
//! Both count greetings in the plugin's own SQLite file (`TTING_TASK_MANAGER_PLUGIN_DB`); the app runs `migrations/` on it.
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

const MCP_PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const METHOD_NOT_FOUND: i64 = -32601;
const ENV_PREFIX: &str = "TTING_TASK_MANAGER_";
const LEGACY_ENV_PREFIX: &str = "TTING_OS_"; // keep-legacy-name

type RpcResult = Result<Value, (i64, String)>;

/// A variable the app sets for the plugin. Apps released before the rename to tting-task-manager set only the legacy prefix.
fn host_env(name: &str) -> Option<String> {
    host_var(name, |key| env::var(key).ok())
}

fn host_var(name: &str, var: impl Fn(&str) -> Option<String>) -> Option<String> {
    var(name).or_else(|| var(&name.replacen(ENV_PREFIX, LEGACY_ENV_PREFIX, 1)))
}

struct Messages(Value);

impl Messages {
    fn load(plugin_dir: &Path, lang: &str) -> Self {
        let read = |lang: &str| {
            let text =
                fs::read_to_string(plugin_dir.join("locales").join(format!("{lang}.json"))).ok()?;
            serde_json::from_str(&text).ok()
        };
        Messages(read(lang).or_else(|| read("en")).unwrap_or(Value::Null))
    }

    fn get(&self, key: &str) -> String {
        let pointer = format!("/{}", key.replace('.', "/"));
        self.0
            .pointer(&pointer)
            .and_then(Value::as_str)
            .unwrap_or(key)
            .to_string()
    }
}

fn greet_text(config: &Value, messages: &Messages, name: &str) -> String {
    let greeting = match config
        .get("greeting")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        Some(g) if !g.is_empty() => g.to_string(),
        _ => messages.get("greet.default_greeting"),
    };
    let name = match name.trim() {
        "" => messages.get("greet.everyone"),
        n => n.to_string(),
    };
    let text = messages
        .get("greet.text")
        .replace("{greeting}", &greeting)
        .replace("{name}", &name);
    if config.get("loud").and_then(Value::as_bool).unwrap_or(false) {
        text.to_uppercase()
    } else {
        text
    }
}

/// Records one greeting and returns how many were sent. `None` when the app gives no storage file.
fn record_greeting(name: &str) -> Option<i64> {
    let db = rusqlite::Connection::open(host_env("TTING_TASK_MANAGER_PLUGIN_DB")?).ok()?;
    db.busy_timeout(std::time::Duration::from_secs(5)).ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    db.execute(
        "INSERT INTO greetings (name, at) VALUES (?1, ?2)",
        rusqlite::params![name.trim(), now],
    )
    .ok()?;
    db.query_row("SELECT count(*) FROM greetings", [], |r| r.get(0))
        .ok()
}

fn plugin_dir() -> PathBuf {
    if let Some(dir) = host_env("TTING_TASK_MANAGER_PLUGIN_DIR") {
        return PathBuf::from(dir);
    }
    let exe = env::current_exe().unwrap_or_default();
    exe.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)
}

fn send(out: &mut impl Write, msg: &Value) -> io::Result<()> {
    writeln!(out, "{msg}")?;
    out.flush()
}

fn response(id: Value, result: RpcResult) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    }
}

struct Plugin {
    dir: PathBuf,
    data_dir: PathBuf,
    lang: String,
    config: Value,
    seq: u64,
}

impl Plugin {
    fn messages(&self) -> Messages {
        Messages::load(&self.dir, &self.lang)
    }

    fn snapshot(&self) -> io::Result<()> {
        let text = json!({ "config": self.config, "lang": self.lang }).to_string();
        write_atomic(&self.data_dir.join("settings.json"), &text)
    }

    /// The app shows a notice as `<plugin name>: <text>`, so the text leaves the name out.
    fn notify(&mut self, out: &mut impl Write, key: &str, vars: Value) -> io::Result<()> {
        self.seq += 1;
        let params = json!({ "key": key, "vars": vars, "level": "info" });
        send(
            out,
            &json!({ "jsonrpc": "2.0", "id": format!("p:{}", self.seq), "method": "host.notify", "params": params }),
        )
    }

    fn handle(&mut self, out: &mut impl Write, method: &str, params: &Value) -> RpcResult {
        let io_error = |e: io::Error| (-32603, e.to_string());
        match method {
            "activate" => {
                let host = &params["host"];
                if let Some(dir) = host["dir"].as_str() {
                    self.dir = PathBuf::from(dir);
                }
                self.data_dir = PathBuf::from(host["data_dir"].as_str().unwrap_or_default());
                self.lang = host["lang"].as_str().unwrap_or("en").to_string();
                self.config = host["config"].clone();
                self.snapshot().map_err(io_error)?;
                Ok(json!({ "methods": ["greet"], "tick": false, "page": false }))
            }
            "call" if params["method"] == "greet" => {
                let name = params["args"]["name"].as_str().unwrap_or_default();
                let text = greet_text(&self.config, &self.messages(), name);
                let count = record_greeting(name);
                self.notify(out, "notice.greeted", json!({ "text": text }))
                    .map_err(io_error)?;
                Ok(json!({ "text": text, "count": count }))
            }
            "config_changed" => {
                self.config = params["config"].clone();
                self.snapshot().map_err(io_error)?;
                Ok(Value::Null)
            }
            "lang_changed" => {
                self.lang = params["lang"].as_str().unwrap_or("en").to_string();
                self.snapshot().map_err(io_error)?;
                Ok(Value::Null)
            }
            "dispose" => Ok(Value::Null),
            "call" => Err((
                METHOD_NOT_FOUND,
                format!(
                    "method not found: {}",
                    params["method"].as_str().unwrap_or_default()
                ),
            )),
            _ => Err((METHOD_NOT_FOUND, format!("method not found: {method}"))),
        }
    }
}

fn serve() -> io::Result<()> {
    let mut plugin = Plugin {
        dir: plugin_dir(),
        data_dir: PathBuf::new(),
        lang: "en".into(),
        config: json!({}),
        seq: 0,
    };
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(method) = msg["method"].as_str() else {
            if let Some(error) = msg.get("error") {
                eprintln!("host answered {} with {error}", msg["id"]);
            }
            continue;
        };
        let result = plugin.handle(&mut out, method, &msg["params"]);
        if let Some(id) = msg.get("id") {
            send(&mut out, &response(id.clone(), result))?;
        }
        if method == "dispose" {
            break;
        }
    }
    Ok(())
}

fn mcp_settings() -> Value {
    let data = host_env("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default();
    fs::read_to_string(Path::new(&data).join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}))
}

fn mcp_handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str()?;
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"]
                .as_str()
                .filter(|v| MCP_PROTOCOLS.contains(v));
            let version = host_env("TTING_TASK_MANAGER_PLUGIN_VERSION")
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
            Ok(json!({
                "protocolVersion": asked.unwrap_or(MCP_PROTOCOLS[0]),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "hello", "version": version },
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": [{
            "name": "hello_greet",
            "description": "Greets a person with the greeting set in the tting-task-manager Hello plugin.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string", "description": "Who to greet" } },
                "additionalProperties": false,
            },
        }] })),
        "tools/call" if msg["params"]["name"] == "hello_greet" => {
            let settings = mcp_settings();
            let lang = settings["lang"]
                .as_str()
                .map(String::from)
                .or_else(|| host_env("TTING_TASK_MANAGER_LANG"));
            let messages = Messages::load(&plugin_dir(), lang.as_deref().unwrap_or("en"));
            let name = msg["params"]["arguments"]["name"]
                .as_str()
                .unwrap_or_default();
            let text = greet_text(&settings["config"], &messages, name);
            let count = record_greeting(name);
            Ok(json!({ "content": [
                { "type": "text", "text": text },
                { "type": "text", "text": json!({ "text": text, "count": count }).to_string() },
            ] }))
        }
        "tools/call" => Ok(json!({
            "content": [{ "type": "text", "text": format!("unknown tool: {}", msg["params"]["name"].as_str().unwrap_or_default()) }],
            "isError": true,
        })),
        _ => Err((METHOD_NOT_FOUND, format!("method not found: {method}"))),
    };
    Some(response(id, result))
}

fn mcp() -> io::Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(msg) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let reply = match &msg {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(mcp_handle).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            single => mcp_handle(single),
        };
        if let Some(reply) = reply {
            send(&mut out, &reply)?;
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    if env::args().nth(1).as_deref() == Some("mcp") {
        mcp()
    } else {
        serve()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages() -> Messages {
        Messages(
            json!({ "greet": { "default_greeting": "Hello", "everyone": "everyone", "text": "{greeting}, {name}!" } }),
        )
    }

    #[test]
    fn greets_with_defaults_and_settings() {
        assert_eq!(
            greet_text(&json!({ "greeting": "" }), &messages(), " "),
            "Hello, everyone!"
        );
        assert_eq!(
            greet_text(
                &json!({ "greeting": "Hi", "loud": true }),
                &messages(),
                "Ana"
            ),
            "HI, ANA!"
        );
    }

    #[test]
    fn notices_leave_the_plugin_name_to_the_app() {
        for lang in ["en", "ja", "zh-Hans", "ko", "es", "fr", "pt-BR"] {
            let messages = Messages::load(Path::new(env!("CARGO_MANIFEST_DIR")), lang);
            let notice = messages.get("notice.greeted");
            assert!(notice.contains("{text}"), "{lang}: {notice}");
            assert!(!notice.contains(&messages.get("name")), "{lang}: {notice}");
        }
    }

    #[test]
    fn counts_greetings_in_its_own_storage() {
        let dir = std::env::temp_dir().join(format!("hello-db-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello.sqlite");
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute_batch(include_str!("../migrations/0001_greetings.sql"))
            .unwrap();
        // SAFETY: the only test that reads this variable.
        unsafe { env::set_var("TTING_TASK_MANAGER_PLUGIN_DB", &file) };
        assert_eq!(record_greeting("Ana"), Some(1));
        assert_eq!(record_greeting("Bo"), Some(2));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_app_variables_under_the_new_prefix_then_the_legacy_one() {
        let old_app = |key: &str| {
            key.starts_with(LEGACY_ENV_PREFIX)
                .then(|| format!("old {key}"))
        };
        let both = |key: &str| Some(format!("set {key}"));
        let legacy_db = format!("old {LEGACY_ENV_PREFIX}PLUGIN_DB");
        assert_eq!(
            host_var("TTING_TASK_MANAGER_PLUGIN_DB", old_app),
            Some(legacy_db)
        );
        assert_eq!(
            host_var("TTING_TASK_MANAGER_LANG", both).as_deref(),
            Some("set TTING_TASK_MANAGER_LANG")
        );
        assert_eq!(host_var("TTING_TASK_MANAGER_LANG", |_| None), None);
    }

    #[test]
    fn mcp_answers_requests_and_ignores_notifications() {
        let init = mcp_handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2024-11-05" } }),
        );
        assert_eq!(init.unwrap()["result"]["protocolVersion"], "2024-11-05");
        assert!(
            mcp_handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .is_none()
        );
        let unknown = mcp_handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "nope" })).unwrap();
        assert_eq!(unknown["error"]["code"], METHOD_NOT_FOUND);
    }
}
