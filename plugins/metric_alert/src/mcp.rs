//! Standalone stdio MCP server over the plugin's SQLite file: recent alerts for agents.
use crate::store::{AlertQuery, Store, db_path};
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn store() -> Store {
    let data = PathBuf::from(env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default());
    Store::new(&db_path(&data, None))
}

pub fn tools() -> Value {
    json!([{
        "name": "metric_alert_recent",
        "description": "Recent alerts from the tting-task-manager metric alert plugin: anomaly, threshold, scheduled and report alerts with the metric value, what it was compared with, the summary lines and whether someone acknowledged it.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "since": { "type": "string", "description": "Only alerts at or after this time, RFC 3339 or YYYY-MM-DD (UTC)" },
                "status": { "type": "string", "enum": ["new", "acked"], "description": "new: not acknowledged yet" },
                "rule": { "type": "string", "description": "Only alerts of this rule id" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }
    }])
}

fn content(summary: String, data: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": summary }, { "type": "text", "text": data.to_string() }] })
}

fn fail(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

pub fn call(store: &Store, name: &str, args: &Value) -> Value {
    if name != "metric_alert_recent" {
        return fail(&format!("unknown tool: {name}"));
    }
    let since = args["since"].as_str().map(|s| if s.len() == 10 { format!("{s}T00:00:00Z") } else { s.to_string() });
    let status = args["status"].as_str().filter(|s| *s == "new" || *s == "acked");
    let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
    let list = store.alerts(&AlertQuery { since: since.as_deref(), status, rule: args["rule"].as_str(), limit });
    let lines: Vec<String> = list
        .iter()
        .map(|a| {
            let body = if a.summary.len() > 1 { a.summary.join(" / ") } else { a.text.clone() };
            format!("- {} [{}] {} ({}): {} [{}]", a.at, a.id, a.title, a.kind, body, a.status)
        })
        .collect();
    let summary = if list.is_empty() { "0 alerts".to_string() } else { format!("{} alerts\n{}", list.len(), lines.join("\n")) };
    content(summary, json!({ "alerts": list }))
}

fn answer(store: &Store, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOLS[0]);
            let version = if PROTOCOLS.contains(&asked) { asked } else { PROTOCOLS[0] };
            json!({ "protocolVersion": version, "capabilities": { "tools": {} }, "serverInfo": { "name": "metric-alert", "version": env!("CARGO_PKG_VERSION") } })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => call(store, msg["params"]["name"].as_str().unwrap_or_default(), &msg["params"]["arguments"]),
        _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {method}") } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn run() {
    let store = store();
    let mut out = io::stdout();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let reply = match &msg {
            Value::Array(batch) => {
                let r: Vec<Value> = batch.iter().filter_map(|m| answer(&store, m)).collect();
                if r.is_empty() { None } else { Some(Value::Array(r)) }
            }
            m => answer(&store, m),
        };
        if let Some(r) = reply {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
}
