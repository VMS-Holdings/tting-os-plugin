//! Standalone stdio MCP server over the plugin's SQLite file. It runs without the app, so it has no model. Postgres objects
//! work when the CLI shim passes the `postgres_url` secret on the first line (`tting_task_manager/secrets`).
use crate::data::engine::Engine;
use crate::{alert, assist, data, db, docs};
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

struct Server {
    engine: Engine,
    alerts: alert::store::Store,
    recs: assist::store::Store,
    docs: docs::store::Store,
}

pub fn content(summary: String, data: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": summary }, { "type": "text", "text": data.to_string() }] })
}

pub fn fail(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn tools() -> Vec<Value> {
    [
        data::mcp::tools(),
        alert::mcp::tools(),
        assist::mcp::tools(),
        docs::mcp::tools(),
    ]
    .iter()
    .flat_map(|t| t.as_array().cloned().unwrap_or_default())
    .collect()
}

impl Server {
    fn new(data: PathBuf) -> Self {
        let file = db::db_path(&data, None);
        Server {
            engine: Engine::new(data::store::Store::new(&data, &file), None),
            alerts: alert::store::Store::new(&file),
            recs: assist::store::Store::new(&file),
            docs: docs::store::Store::new(&file),
        }
    }

    fn call(&self, name: &str, args: &Value) -> Value {
        match name {
            "customer_service_alerts" => alert::mcp::call(&self.alerts, name, args),
            "customer_service_recommend" => assist::mcp::call(&self.recs, name, args),
            "customer_service_ask_documents" | "customer_service_search_documents" => {
                docs::mcp::call(&self.docs, name, args)
            }
            _ => data::mcp::call(&self.engine, name, args),
        }
    }

    fn handle(&mut self, msg: &Value) -> Option<Value> {
        let method = msg["method"].as_str()?;
        if method == "tting_task_manager/secrets" {
            let p = &msg["params"];
            let url = p["postgres_url"]
                .as_str()
                .or_else(|| p["secrets"]["postgres_url"].as_str());
            self.engine.pg_url = url.map(String::from).filter(|u| !u.trim().is_empty());
            return None;
        }
        let id = msg.get("id")?.clone();
        let result = match method {
            "initialize" => {
                let asked = msg["params"]["protocolVersion"]
                    .as_str()
                    .filter(|v| PROTOCOLS.contains(v));
                let version = env::var("TTING_TASK_MANAGER_PLUGIN_VERSION")
                    .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
                json!({ "protocolVersion": asked.unwrap_or(PROTOCOLS[0]), "capabilities": { "tools": { "listChanged": false } }, "serverInfo": { "name": "customer-service", "version": version } })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => self.call(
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
}

pub fn run() {
    let mut server = Server::new(PathBuf::from(
        env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default(),
    ));
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let reply = match &msg {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| server.handle(m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            single => server.handle(single),
        };
        if let Some(reply) = reply {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_answered_by_its_section() {
        let dir = env::temp_dir().join(format!("customer_service_mcp_{}", std::process::id()));
        let mut server = Server::new(dir.clone());
        let list = server
            .handle(&json!({ "id": 1, "method": "tools/list" }))
            .unwrap();
        let names: Vec<String> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names.len(), 7);
        for name in names {
            assert!(
                !server
                    .call(&name, &json!({}))
                    .to_string()
                    .contains("unknown tool"),
                "{name}"
            );
        }
        assert_eq!(server.call("nope", &json!({}))["isError"], true);
        let _ = std::fs::remove_dir_all(dir);
    }
}
