//! Standalone stdio MCP server over the plugin's SQLite file. It has no model and cannot reach other plugins,
//! so `action_assist_recommend` returns the newest saved recommendation for the alert or metric, and when there is
//! none it queues one: the plugin process runs queued requests on its next tick (within about a minute).
use crate::model::*;
use crate::store::{Store, db_path};
use crate::util::{new_id, now};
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
        "name": "action_assist_recommend",
        "description": "Responses to a metric alert or a metric question from the tting-task-manager response suggestions plugin. \
Each option has a title, why, evidence (metric values and document paths it rests on), steps, expected effect and risk. \
Returns the newest saved recommendation for the alert or metric. When there is none, or `refresh` is true, it queues a new one \
and returns status `queued`: call again after about a minute with the same arguments.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "alert_id": { "type": "string", "description": "Alert id from the metric alert plugin (metric_alert_recent)" },
                "metric": { "type": "string", "description": "Data link metric id or exact name, when there is no alert" },
                "question": { "type": "string", "description": "What to respond to, in plain words" },
                "refresh": { "type": "boolean", "description": "Queue a new recommendation even when one is saved" }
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

fn summary(r: &Rec) -> String {
    let title = r.context.as_ref().map(|c| c.title.clone()).unwrap_or_default();
    match r.status.as_str() {
        "queued" | "running" => format!("{} [{}]: {}. Call again in about a minute.", title, r.id, r.status),
        "error" => format!("{} [{}]: failed ({})", title, r.id, r.error.clone().unwrap_or_default()),
        "empty" => format!("{} [{}]: no option was backed by evidence", title, r.id),
        _ => {
            let mut lines = vec![format!("{} [{}], {}", title, r.id, r.at)];
            for o in &r.options {
                let ev: Vec<String> = o.evidence.iter().map(|e| match (&e.value, &e.path) {
                    (Some(v), _) => format!("{} {}", e.label, v),
                    (None, Some(p)) => p.clone(),
                    _ => e.label.clone(),
                }).collect();
                lines.push(format!("{}. {}: {} (evidence: {})", o.n, o.title, o.why, ev.join(", ")));
                for s in o.steps.iter().filter(|s| s.on) {
                    lines.push(format!("   - {}", s.text));
                }
                if !o.effect.is_empty() {
                    lines.push(format!("   effect: {}", o.effect));
                }
                if !o.risk.is_empty() {
                    lines.push(format!("   risk: {}", o.risk));
                }
            }
            lines.join("\n")
        }
    }
}

pub fn call(store: &Store, name: &str, args: &Value) -> Value {
    if name != "action_assist_recommend" {
        return fail(&format!("unknown tool: {name}"));
    }
    let alert = args["alert_id"].as_str().unwrap_or_default().trim().to_string();
    let metric = args["metric"].as_str().unwrap_or_default().trim().to_string();
    let question = args["question"].as_str().unwrap_or_default().trim().to_string();
    if alert.is_empty() && metric.is_empty() && question.is_empty() {
        return fail("Give alert_id, metric or question.");
    }
    let refresh = args["refresh"].as_bool() == Some(true);
    if !refresh
        && (!alert.is_empty() || !metric.is_empty())
        && let Some(r) = store.latest("recommend", &alert, &metric)
        && r.status != "error"
        && (question.is_empty() || r.source.question == question)
    {
        return content(summary(&r), json!(r));
    }
    // One queued request per source is enough.
    if let Some(r) = store.recs_with_status("queued").into_iter().find(|r| r.source.alert.as_ref().map(|a| a.id.as_str()).unwrap_or("") == alert && r.source.metric == metric && r.source.question == question) {
        return content(summary(&r), json!(r));
    }
    let scope: Scope = store.kv_get("scope").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let lang = store.kv_get("settings").and_then(|v| v["lang"].as_str().map(String::from)).unwrap_or_else(|| "en".into());
    let rec = Rec {
        id: new_id(),
        kind: "recommend".into(),
        at: now(),
        status: "queued".into(),
        source: Source {
            alert: (!alert.is_empty()).then(|| AlertRef { id: alert.clone(), ..Default::default() }),
            metric,
            question,
            ..Default::default()
        },
        scope,
        origin: "mcp".into(),
        lang,
        ..Default::default()
    };
    if let Err(e) = store.put_rec(&rec) {
        return fail(&format!("storage: {e}"));
    }
    content(summary(&rec), json!(rec))
}

fn answer(store: &Store, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOLS[0]);
            let version = if PROTOCOLS.contains(&asked) { asked } else { PROTOCOLS[0] };
            json!({ "protocolVersion": version, "capabilities": { "tools": {} }, "serverInfo": { "name": "action-assist", "version": env!("CARGO_PKG_VERSION") } })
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
