//! Standalone stdio MCP server over the plugin's SQLite file. Postgres objects work when the CLI shim passes the
//! `postgres_url` secret on the first line (`tting_task_manager/secrets`).
use crate::engine::Engine;
use crate::store::{Store, db_path};
use crate::util::format_value;
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn store() -> Store {
    let data = PathBuf::from(env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default());
    Store::new(&data, &db_path(&data, None))
}

fn lang(store: &Store) -> String {
    store
        .kv_get("settings")
        .and_then(|s| s["lang"].as_str().map(String::from))
        .or_else(|| env::var("TTING_TASK_MANAGER_LANG").ok())
        .unwrap_or_else(|| "en".into())
}

fn filters_schema() -> Value {
    json!({
        "type": "array",
        "description": "Conditions: field is a column of the object or ai:<AI property id>",
        "items": {
            "type": "object",
            "properties": {
                "field": { "type": "string" },
                "op": { "type": "string", "enum": crate::model::FILTER_OPS },
                "values": { "type": "array", "items": {} }
            },
            "required": ["field", "op"],
            "additionalProperties": false
        }
    })
}

pub fn tools() -> Value {
    json!([
        {
            "name": "data_link_metrics",
            "description": "Metrics defined in the tting-task-manager data link plugin: id, name, object, how it is computed, unit, good direction, target, fields it can be split by.",
            "inputSchema": { "type": "object", "properties": { "object": { "type": "string", "description": "Only metrics of this object (id or name)" } }, "additionalProperties": false }
        },
        {
            "name": "data_link_query",
            "description": "Values of one metric over time from the data link plugin. Returns a series of { t, value, by? } plus total, unit, target and good direction.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "metric": { "type": "string", "description": "Metric id or name from data_link_metrics" },
                    "from": { "type": "string", "description": "First day, YYYY-MM-DD" },
                    "to": { "type": "string", "description": "Last day, YYYY-MM-DD (inclusive)" },
                    "grain": { "type": "string", "enum": ["hour", "day", "week", "month"] },
                    "by": { "type": "string", "description": "Split by this field" },
                    "filters": filters_schema()
                },
                "required": ["metric"],
                "additionalProperties": false
            }
        },
        {
            "name": "data_link_records",
            "description": "Records (rows) of one object in the data link plugin, with filters, search, sort and paging. AI property values come back as fields named ai:<id>.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object": { "type": "string", "description": "Object id or name" },
                    "filters": filters_schema(),
                    "q": { "type": "string", "description": "Text to look for in text fields" },
                    "columns": { "type": "array", "items": { "type": "string" } },
                    "sort": { "type": "object", "properties": { "field": { "type": "string" }, "dir": { "type": "string", "enum": ["asc", "desc"] } }, "additionalProperties": false },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "offset": { "type": "integer", "minimum": 0 }
                },
                "required": ["object"],
                "additionalProperties": false
            }
        }
    ])
}

fn content(summary: String, data: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": summary }, { "type": "text", "text": data.to_string() }] })
}

fn fail(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn object(store: &Store, key: &str) -> Option<crate::model::Object> {
    store.object(key).or_else(|| store.objects().into_iter().find(|o| o.name == key))
}

pub fn call(engine: &Engine, name: &str, args: &Value) -> Value {
    let store = &engine.store;
    let lang = lang(store);
    match name {
        "data_link_metrics" => {
            let only = args["object"].as_str().and_then(|o| object(store, o)).map(|o| o.id);
            let list: Vec<Value> = store
                .metrics()
                .into_iter()
                .filter(|m| only.as_ref().is_none_or(|o| &m.object == o))
                .map(|m| {
                    let object = store.object(&m.object).map(|o| o.name).unwrap_or_default();
                    json!({ "id": m.id, "name": m.name, "description": m.description, "object": object, "kind": m.kind_label(),
                            "unit": m.unit, "good_direction": m.good_direction, "target": m.target, "grain": m.grain, "by": m.by })
                })
                .collect();
            let lines: Vec<String> = list
                .iter()
                .map(|m| format!("- {} [{}] ({}, {})", m["name"].as_str().unwrap_or_default(), m["id"].as_str().unwrap_or_default(), m["object"].as_str().unwrap_or_default(), m["kind"].as_str().unwrap_or_default()))
                .collect();
            content(format!("{} metrics\n{}", list.len(), lines.join("\n")), json!({ "metrics": list }))
        }
        "data_link_query" => {
            let key = args["metric"].as_str().unwrap_or_default();
            let Some(m) = store.metric(key).or_else(|| store.metrics().into_iter().find(|m| m.name == key)) else {
                return fail("No metric with that id or name. Call data_link_metrics first.");
            };
            let r = engine.ask_from(&m, args).and_then(|ask| engine.query_json(&m, &ask));
            match r {
                Ok(v) => {
                    let unit = v["unit"].as_str().unwrap_or_default().to_string();
                    let total = v["total"].as_f64().map(|t| format_value(t, &unit, &lang)).unwrap_or_else(|| "-".into());
                    let lines: Vec<String> = v["series"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                        .iter()
                        .take(60)
                        .map(|p| {
                            let by = p["by"].as_str().map(|b| format!(" {b}")).unwrap_or_default();
                            format!("{}{by}: {}", p["t"].as_str().unwrap_or_default(), format_value(p["value"].as_f64().unwrap_or(0.0), &unit, &lang))
                        })
                        .collect();
                    content(format!("{} {}..{} ({}): {total}\n{}", m.name, v["from"].as_str().unwrap_or_default(), v["to"].as_str().unwrap_or_default(), v["grain"].as_str().unwrap_or_default(), lines.join("\n")), v)
                }
                Err(e) => fail(&format!("Query failed: {e}")),
            }
        }
        "data_link_records" => {
            let Some(o) = object(store, args["object"].as_str().unwrap_or_default()) else {
                return fail("No object with that id or name.");
            };
            let mut a = args.clone();
            a["limit"] = json!(args["limit"].as_i64().unwrap_or(20).clamp(1, 200));
            match engine.records(&o, &a) {
                Ok(v) => content(format!("{}: {} of {} records", o.name, v["rows"].as_array().map(Vec::len).unwrap_or(0), v["total"]), v),
                Err(e) => fail(&format!("Read failed: {e}")),
            }
        }
        _ => fail(&format!("unknown tool: {name}")),
    }
}

fn handle(engine: &mut Engine, msg: &Value) -> Option<Value> {
    let method = msg["method"].as_str()?;
    if method == "tting_task_manager/secrets" {
        let p = &msg["params"];
        let url = p["postgres_url"].as_str().or_else(|| p["secrets"]["postgres_url"].as_str());
        engine.pg_url = url.map(String::from).filter(|u| !u.trim().is_empty());
        return None;
    }
    let id = msg.get("id")?.clone();
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().filter(|v| PROTOCOLS.contains(v));
            let version = env::var("TTING_TASK_MANAGER_PLUGIN_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
            json!({ "protocolVersion": asked.unwrap_or(PROTOCOLS[0]), "capabilities": { "tools": { "listChanged": false } }, "serverInfo": { "name": "data-link", "version": version } })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => call(engine, msg["params"]["name"].as_str().unwrap_or_default(), &msg["params"]["arguments"]),
        _ => {
            return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {method}") } }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn run() {
    let mut engine = Engine::new(store(), None);
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let reply = match &msg {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| handle(&mut engine, m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            single => handle(&mut engine, single),
        };
        if let Some(reply) = reply {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
}
