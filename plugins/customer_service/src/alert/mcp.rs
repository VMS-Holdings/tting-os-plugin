//! MCP tool: recent alerts.
use crate::alert::store::{AlertQuery, Store};
use crate::mcp::{content, fail};
use serde_json::{Value, json};

pub fn tools() -> Value {
    json!([{
        "name": "customer_service_alerts",
        "description": "Recent alerts from the tting-task-manager Customer Service plugin: anomaly, threshold, scheduled and report alerts with the metric value, what it was compared with, the summary lines and whether someone acknowledged it.",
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

pub fn call(store: &Store, name: &str, args: &Value) -> Value {
    if name != "customer_service_alerts" {
        return fail(&format!("unknown tool: {name}"));
    }
    let since = args["since"].as_str().map(|s| {
        if s.len() == 10 {
            format!("{s}T00:00:00Z")
        } else {
            s.to_string()
        }
    });
    let status = args["status"]
        .as_str()
        .filter(|s| *s == "new" || *s == "acked");
    let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
    let list = store.alerts(&AlertQuery {
        since: since.as_deref(),
        status,
        rule: args["rule"].as_str(),
        limit,
    });
    let lines: Vec<String> = list
        .iter()
        .map(|a| {
            let body = if a.summary.len() > 1 {
                a.summary.join(" / ")
            } else {
                a.text.clone()
            };
            format!(
                "- {} [{}] {} ({}): {} [{}]",
                a.at, a.id, a.title, a.kind, body, a.status
            )
        })
        .collect();
    let summary = if list.is_empty() {
        "0 alerts".to_string()
    } else {
        format!("{} alerts\n{}", list.len(), lines.join("\n"))
    };
    content(summary, json!({ "alerts": list }))
}
