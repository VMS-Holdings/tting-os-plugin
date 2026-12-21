use crate::store::{Store, db_path, parse_time};
use chrono::Utc;
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn store() -> Store {
    let data = PathBuf::from(env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default());
    Store::new(&data, &db_path(&data, None))
}

fn tools() -> Value {
    json!([
        {
            "name": "daily_article_recent",
            "description": "Recent articles made by the tting-task-manager daily article plugin from the user's blogs: id, title, three-line summary, source URL, whether it is saved.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": { "type": "integer", "minimum": 1, "maximum": 365, "description": "Look back this many days (default 7)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "At most this many articles (default 20)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "daily_article_read",
            "description": "The full rewritten article (Markdown) of one daily article item.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": "Item id from daily_article_recent" } },
                "required": ["id"],
                "additionalProperties": false
            }
        }
    ])
}

fn content(summary: String, data: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": summary }, { "type": "text", "text": data.to_string() }] })
}

fn call(name: &str, args: &Value) -> Value {
    let store = store();
    match name {
        "daily_article_recent" => {
            let days = args["days"].as_i64().unwrap_or(7).clamp(1, 365);
            let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
            let since = Utc::now() - chrono::Duration::days(days);
            let items: Vec<Value> = store
                .items()
                .into_iter()
                .filter(|i| i.status == "ready" && parse_time(&i.fetched_at).is_some_and(|t| t >= since))
                .take(limit)
                .map(|i| json!({ "id": i.id, "title": i.title, "summary": i.summary, "url": i.url, "site": i.site, "lang": i.lang, "published_at": i.published_at, "saved": i.saved_at.is_some() }))
                .collect();
            let lines: Vec<String> = items
                .iter()
                .map(|i| {
                    format!(
                        "- {} ({}) [{}]",
                        i["title"].as_str().unwrap_or_default(),
                        i["url"].as_str().unwrap_or_default(),
                        i["id"].as_str().unwrap_or_default()
                    )
                })
                .collect();
            content(
                format!("{} articles\n{}", items.len(), lines.join("\n")),
                json!({ "items": items }),
            )
        }
        "daily_article_read" => match args["id"].as_str().and_then(|id| store.item(id)) {
            Some(i) => content(
                format!("# {}\n\n{}", i.title, i.article),
                json!({ "id": i.id, "title": i.title, "url": i.url, "article": i.article }),
            ),
            None => {
                json!({ "content": [{ "type": "text", "text": "No article with that id." }], "isError": true })
            }
        },
        _ => {
            json!({ "content": [{ "type": "text", "text": format!("unknown tool: {name}") }], "isError": true })
        }
    }
}

fn handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str()?;
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"]
                .as_str()
                .filter(|v| PROTOCOLS.contains(v));
            let version = env::var("TTING_TASK_MANAGER_PLUGIN_VERSION")
                .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
            json!({ "protocolVersion": asked.unwrap_or(PROTOCOLS[0]), "capabilities": { "tools": { "listChanged": false } }, "serverInfo": { "name": "daily-article", "version": version } })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => call(
            msg["params"]["name"].as_str().unwrap_or_default(),
            &msg["params"]["arguments"],
        ),
        _ => {
            return Some(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {method}") } }),
            );
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn run() {
    if let Err(e) = store().import_json_files() {
        eprintln!("storage: {e}");
    }
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let reply = match &msg {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(handle).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            single => handle(single),
        };
        if let Some(reply) = reply {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
}
