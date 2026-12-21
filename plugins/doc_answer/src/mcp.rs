//! Standalone stdio MCP server over the plugin's SQLite file. It runs without the app, so it has no model:
//! `doc_answer_ask` returns the numbered passages and the client's own model writes the answer from them.
use crate::search;
use crate::store::{Store, db_path};
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn store() -> Store {
    let data = PathBuf::from(env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default());
    Store::new(&data, &db_path(&data, None))
}

pub fn tools() -> Value {
    json!([
        {
            "name": "doc_answer_ask",
            "description": "Finds the paragraphs of the user's documents (vault folders and files added to the tting-task-manager document answer plugin) that answer a question. Returns numbered passages with file paths. Answer only from them and cite the numbers like [1]; when there are none, say the documents do not cover it.",
            "inputSchema": { "type": "object", "properties": { "question": { "type": "string" } }, "required": ["question"], "additionalProperties": false }
        },
        {
            "name": "doc_answer_search",
            "description": "Full-text search over the paragraphs indexed by the document answer plugin. Returns ranked paragraphs with file path and location (heading, page or rows).",
            "inputSchema": {
                "type": "object",
                "properties": { "query": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 50 } },
                "required": ["query"],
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

fn loc(l: &str) -> String {
    if let Some(p) = l.strip_prefix("p:") {
        format!("page {p}")
    } else if let Some(r) = l.strip_prefix("r:") {
        format!("rows {r}")
    } else {
        l.to_string()
    }
}

pub fn call(store: &Store, name: &str, args: &Value) -> Value {
    let scopes: Vec<String> = store.scopes().into_iter().filter(|s| s.enabled).map(|s| s.id).collect();
    let (text, limit) = match name {
        "doc_answer_ask" => (args["question"].as_str().unwrap_or_default(), 12),
        "doc_answer_search" => (args["query"].as_str().unwrap_or_default(), args["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize),
        _ => return fail(&format!("unknown tool: {name}")),
    };
    if text.trim().is_empty() {
        return fail("Give a question or query.");
    }
    let (hits, terms) = search::search(store, text, &scopes, limit);
    let results: Vec<Value> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| json!({ "n": i + 1, "source": h.rel, "path": h.path, "where": loc(&h.loc), "text": h.text }))
        .collect();
    if hits.is_empty() {
        return content("No paragraph in the documents matches. Say the documents do not cover it.".into(), json!({ "passages": [], "terms": terms }));
    }
    let lines: Vec<String> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let w = loc(&h.loc);
            let w = if w.is_empty() { String::new() } else { format!(" ({w})") };
            format!("[{}] {}{w}\n{}", i + 1, h.rel, h.text)
        })
        .collect();
    let head = if name == "doc_answer_ask" {
        "Answer only from these passages and cite their numbers like [1]. If they do not answer the question, say so."
    } else {
        "Paragraphs found"
    };
    content(format!("{head}\n\n{}", lines.join("\n\n")), json!({ "passages": results, "terms": terms }))
}

fn handle(store: &Store, msg: &Value) -> Option<Value> {
    let method = msg["method"].as_str()?;
    let id = msg.get("id")?.clone();
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().filter(|v| PROTOCOLS.contains(v));
            let version = env::var("TTING_TASK_MANAGER_PLUGIN_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
            json!({ "protocolVersion": asked.unwrap_or(PROTOCOLS[0]), "capabilities": { "tools": { "listChanged": false } }, "serverInfo": { "name": "doc-answer", "version": version } })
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
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let reply = match &msg {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| handle(&store, m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            single => handle(&store, single),
        };
        if let Some(reply) = reply {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
}
