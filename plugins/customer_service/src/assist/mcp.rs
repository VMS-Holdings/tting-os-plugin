//! MCP tool: suggested responses. The MCP server has no model, so a new request is queued and the plugin process runs it on
//! its next tick (within about a minute).
use crate::assist::model::*;
use crate::assist::store::Store;
use crate::mcp::{content, fail};
use crate::util::{new_id, now};
use serde_json::{Value, json};

pub fn tools() -> Value {
    json!([{
        "name": "customer_service_recommend",
        "description": "Responses to a metric alert or a metric question from the tting-task-manager Customer Service plugin. \
    Each option has a title, why, evidence (metric values and document paths it rests on), steps, expected effect and risk. \
    Returns the newest saved recommendation for the alert or metric. When there is none, or `refresh` is true, it queues a new one \
    and returns status `queued`: call again after about a minute with the same arguments.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "alert_id": { "type": "string", "description": "Alert id from customer_service_alerts" },
                "metric": { "type": "string", "description": "Metric id or exact name from customer_service_metrics, when there is no alert" },
                "question": { "type": "string", "description": "What to respond to, in plain words" },
                "refresh": { "type": "boolean", "description": "Queue a new recommendation even when one is saved" }
            },
            "additionalProperties": false
        }
    }])
}

fn summary(r: &Rec) -> String {
    let title = r
        .context
        .as_ref()
        .map(|c| c.title.clone())
        .unwrap_or_default();
    match r.status.as_str() {
        "queued" | "running" => format!(
            "{} [{}]: {}. Call again in about a minute.",
            title, r.id, r.status
        ),
        "error" => format!(
            "{} [{}]: failed ({})",
            title,
            r.id,
            r.error.clone().unwrap_or_default()
        ),
        "empty" => format!("{} [{}]: no option was backed by evidence", title, r.id),
        _ => {
            let mut lines = vec![format!("{} [{}], {}", title, r.id, r.at)];
            for o in &r.options {
                let ev: Vec<String> = o
                    .evidence
                    .iter()
                    .map(|e| match (&e.value, &e.path) {
                        (Some(v), _) => format!("{} {}", e.label, v),
                        (None, Some(p)) => p.clone(),
                        _ => e.label.clone(),
                    })
                    .collect();
                lines.push(format!(
                    "{}. {}: {} (evidence: {})",
                    o.n,
                    o.title,
                    o.why,
                    ev.join(", ")
                ));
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
    if name != "customer_service_recommend" {
        return fail(&format!("unknown tool: {name}"));
    }
    let alert = args["alert_id"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    let metric = args["metric"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    let question = args["question"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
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
    if let Some(r) = store.recs_with_status("queued").into_iter().find(|r| {
        r.source.alert.as_ref().map(|a| a.id.as_str()).unwrap_or("") == alert
            && r.source.metric == metric
            && r.source.question == question
    }) {
        return content(summary(&r), json!(r));
    }
    let scope: Scope = store
        .kv_get("scope")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let lang = store
        .kv_get("settings")
        .and_then(|v| v["lang"].as_str().map(String::from))
        .unwrap_or_else(|| "en".into());
    let rec = Rec {
        id: new_id(),
        kind: "recommend".into(),
        at: now(),
        status: "queued".into(),
        source: Source {
            alert: (!alert.is_empty()).then(|| AlertRef {
                id: alert.clone(),
                ..Default::default()
            }),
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
