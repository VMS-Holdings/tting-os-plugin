//! Standalone stdio MCP server. It has no app connection, so `metric_board_ask` answers from the snapshot the plugin
//! writes into its own SQLite file every hour (totals for common periods and the last 30 days of every metric).
use crate::i18n::Messages;
use crate::store::{Store, db_path};
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// Words for each snapshot period in the seven screen languages. Longer phrases first.
const WINDOWS: [(&str, &[&str]); 8] = [
    ("last_week", &["지난주", "지난 주", "저번 주", "last week", "先週", "上周", "semana pasada", "semaine dernière", "semana passada"]),
    ("this_week", &["이번 주", "이번주", "금주", "this week", "今週", "本周", "esta semana", "cette semaine"]),
    ("last_month", &["지난달", "지난 달", "저번 달", "last month", "先月", "上个月", "mes pasado", "mois dernier", "mês passado"]),
    ("this_month", &["이번 달", "이번달", "this month", "今月", "本月", "este mes", "ce mois", "este mês"]),
    ("yesterday", &["어제", "yesterday", "昨日", "昨天", "ayer", "hier", "ontem"]),
    ("today", &["오늘", "today", "今日", "今天", "hoy", "aujourd'hui", "hoje"]),
    ("last30", &["30일", "한 달", "30 days", "30日", "30天", "30 días", "30 jours", "30 dias"]),
    ("last7", &["7일", "일주일", "7 days", "7日", "7天", "7 días", "7 jours", "7 dias"]),
];

pub fn window_of(q: &str) -> &'static str {
    let q = q.to_lowercase();
    WINDOWS.iter().find(|(_, words)| words.iter().any(|w| q.contains(w))).map(|w| w.0).unwrap_or("last7")
}

fn squash(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The metric whose name best matches the question: the whole name inside the question wins, then shared
/// two-letter pieces.
pub fn best_metric<'a>(q: &str, metrics: &'a [Value]) -> Option<&'a Value> {
    let qs = squash(q);
    let grams = |s: &str| -> Vec<String> {
        let c: Vec<char> = s.chars().collect();
        c.windows(2).map(|w| w.iter().collect()).collect()
    };
    let qg = grams(&qs);
    metrics
        .iter()
        .map(|m| {
            let n = squash(m["name"].as_str().unwrap_or_default());
            let score = if !n.is_empty() && qs.contains(&n) { 1000 + n.chars().count() } else { grams(&n).iter().filter(|g| qg.contains(g)).count() };
            (score, m)
        })
        .filter(|(s, _)| *s >= 2)
        .max_by_key(|(s, _)| *s)
        .map(|(_, m)| m)
}

fn store() -> Store {
    let data = PathBuf::from(env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default());
    Store::new(&data, &db_path(&data, None))
}

pub fn ask(question: &str, snapshot: &Value, msgs: &Messages) -> Value {
    let metrics = snapshot["metrics"].as_array().cloned().unwrap_or_default();
    if metrics.is_empty() {
        return json!({ "content": [{ "type": "text", "text": msgs.t("mcp.no_snapshot", &[]) }], "isError": true });
    }
    let Some(m) = best_metric(question, &metrics) else {
        let names: Vec<&str> = metrics.iter().filter_map(|m| m["name"].as_str()).collect();
        let text = msgs.t("mcp.no_metric", &[("names", &names.join(", "))]);
        return json!({ "content": [{ "type": "text", "text": text }, { "type": "text", "text": json!({ "metrics": names }).to_string() }] });
    };
    let w = window_of(question);
    let win = &m["windows"][w];
    let text = msgs.t("mcp.answer", &[
        ("metric", m["name"].as_str().unwrap_or_default()),
        ("from", win["from"].as_str().unwrap_or_default()),
        ("to", win["to"].as_str().unwrap_or_default()),
        ("value", win["text"].as_str().unwrap_or("-")),
        ("at", snapshot["at"].as_str().unwrap_or_default()),
    ]);
    let body = json!({ "metric": m["name"], "unit": m["unit"], "period": w, "from": win["from"], "to": win["to"], "value": win["value"],
        "target": m["target"], "good_direction": m["good_direction"], "daily_last_30_days": m["daily"], "snapshot_at": snapshot["at"] });
    json!({ "content": [{ "type": "text", "text": text }, { "type": "text", "text": body.to_string() }] })
}

fn tools() -> Value {
    json!([{
        "name": "metric_board_ask",
        "description": "Answers a question about a metric from the tting-task-manager metric board: picks the metric by name and the period \
            (today, yesterday, this or last week, this or last month, last 7 or 30 days) and returns its value and the last 30 days. \
            Numbers come from an hourly snapshot. For other periods or splits use data_link_query.",
        "inputSchema": { "type": "object", "properties": { "question": { "type": "string", "description": "The question, in any language" } },
            "required": ["question"], "additionalProperties": false }
    }])
}

fn handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str()?;
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().filter(|v| PROTOCOLS.contains(v));
            let version = env::var("TTING_TASK_MANAGER_PLUGIN_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
            json!({ "protocolVersion": asked.unwrap_or(PROTOCOLS[0]), "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "metric-board", "version": version } })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" if msg["params"]["name"] == "metric_board_ask" => {
            let st = store();
            let lang = st.kv_get("settings").and_then(|s| s["lang"].as_str().map(String::from)).or_else(|| env::var("TTING_TASK_MANAGER_LANG").ok()).unwrap_or_else(|| "en".into());
            let msgs = Messages::load(&crate::plugin_dir(), &lang);
            let q = msg["params"]["arguments"]["question"].as_str().unwrap_or_default();
            ask(q, &st.kv_get("snapshot").unwrap_or(Value::Null), &msgs)
        }
        "tools/call" => json!({ "content": [{ "type": "text", "text": "unknown tool" }], "isError": true }),
        _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {method}") } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn run() {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let reply = match &msg {
            Value::Array(batch) => {
                let r: Vec<Value> = batch.iter().filter_map(handle).collect();
                (!r.is_empty()).then_some(Value::Array(r))
            }
            one => handle(one),
        };
        if let Some(r) = reply {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_metric_and_period_from_the_question() {
        let metrics = vec![json!({ "name": "문의 수" }), json!({ "name": "첫 응답 시간 P90" }), json!({ "name": "환불률" })];
        assert_eq!(best_metric("지난주 문의 수 알려줘", &metrics).unwrap()["name"], "문의 수");
        assert_eq!(best_metric("첫 응답 시간 어때?", &metrics).unwrap()["name"], "첫 응답 시간 P90");
        assert!(best_metric("날씨", &metrics).is_none());
        assert_eq!(window_of("지난주 문의 수"), "last_week");
        assert_eq!(window_of("What was revenue last month?"), "last_month");
        assert_eq!(window_of("환불률"), "last7");
    }

    #[test]
    fn answers_from_the_snapshot() {
        let msgs = Messages::from(json!({ "mcp": { "answer": "{metric} {from}~{to}: {value}", "no_snapshot": "none", "no_metric": "no: {names}" } }));
        let snap = json!({ "at": "2026-12-21T05:00:00Z", "metrics": [{ "name": "문의 수", "unit": "건",
            "windows": { "last_week": { "from": "2026-12-14", "to": "2026-12-20", "value": 1284, "text": "1,284건" } }, "daily": [] }] });
        let r = ask("지난주 문의 수", &snap, &msgs);
        assert_eq!(r["content"][0]["text"], "문의 수 2026-12-14~2026-12-20: 1,284건");
        assert_eq!(ask("x", &Value::Null, &msgs)["isError"], true);
        assert_eq!(ask("날씨", &snap, &msgs)["content"][0]["text"], "no: 문의 수");
        assert!(handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
    }
}
