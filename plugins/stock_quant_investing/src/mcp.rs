use crate::app::market_today;
use crate::quant::{self, Quant};
use crate::signals::sig;
use crate::store::{self, Store, summary_rows};
use chrono::Utc;
use serde_json::{Value, json};
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn store() -> Store {
    let data = PathBuf::from(env::var("TTING_TASK_MANAGER_PLUGIN_DATA").unwrap_or_default());
    Store::new(&data, &store::db_path(&data, None))
}

fn tools() -> Value {
    json!([
        {
            "name": "stock_report",
            "description": "Daily report of the market-cap leaders in Korea (kr) or the US (us) from the tting-task-manager stock quant investing plugin. Each stock has six signals from -2 to 2 (technical, fundamental, quant, flows, news, relative strength) and their total. Returns the strongest and weakest stocks, the user's watchlist and the quant model board. Paper trading only; no orders are placed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "market": { "type": "string", "enum": ["kr", "us"] },
                    "date": { "type": "string", "description": "YYYY-MM-DD. Latest when omitted." },
                    "top": { "type": "integer", "minimum": 1, "maximum": 200, "description": "How many strongest and weakest stocks (default 10)" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "stock_lookup",
            "description": "Latest report for one stock: price, the six signals with their inputs, news summary and headlines, quant model scores.",
            "inputSchema": {
                "type": "object",
                "properties": { "ticker": { "type": "string", "description": "005930 or AAPL" } },
                "required": ["ticker"],
                "additionalProperties": false
            }
        },
        {
            "name": "stock_watchlist",
            "description": "List, add or remove the user's watchlist stocks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "remove"] },
                    "ticker": { "type": "string" },
                    "market": { "type": "string", "enum": ["kr", "us"] },
                    "note": { "type": "string" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "stock_paper",
            "description": "Quant model paper trading: each model's status (active, bench, disabled), two-week paper return, open portfolios and the rotation schedule.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }
    ])
}

fn content(summary: String, data: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": summary }, { "type": "text", "text": data.to_string() }] })
}

fn error(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn call(name: &str, args: &Value) -> Value {
    let store = store();
    let arg = |k: &str| args[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    match name {
        "stock_report" => {
            let Some(rep) = store.report(arg("date"), arg("market")) else {
                return error("No report yet. Run the plugin once from its screen.");
            };
            let top = args["top"].as_u64().unwrap_or(10).clamp(1, 200) as usize;
            let mut rows = summary_rows(&rep);
            rows.sort_by_key(|r| -sig(&r["composite"]));
            let watch = store.watchlist();
            let mine: Vec<&Value> = rows
                .iter()
                .filter(|r| watch.iter().any(|w| w["ticker"] == r["ticker"]))
                .collect();
            let name_of = |r: Option<&Value>| {
                r.map(|r| format!("{} ({})", r["name"].as_str().unwrap_or(""), r["composite"]))
                    .unwrap_or_else(|| "-".into())
            };
            let summary = format!(
                "{} report {} · {} stocks · strongest {} · weakest {}",
                rep["market"].as_str().unwrap_or("").to_uppercase(),
                rep["date"].as_str().unwrap_or(""),
                rows.len(),
                name_of(rows.first()),
                name_of(rows.last())
            );
            content(
                summary,
                json!({
                    "date": rep["date"], "market": rep["market"], "data_date": rep["data_date"], "index": rep["index"],
                    "top": rows.iter().take(top).collect::<Vec<_>>(), "bottom": rows.iter().rev().take(top).collect::<Vec<_>>(),
                    "watchlist": mine, "quant_models": rep["quant_models"], "vault_file": rep["vault_file"],
                }),
            )
        }
        "stock_lookup" => {
            let t = match store::clean_ticker(arg("ticker").unwrap_or_default()) {
                Ok(t) => t,
                Err(_) => return error("Invalid ticker."),
            };
            let Some((mut s, meta)) = store.find_stock(&t) else {
                return error(&format!("{t} is not in the recent reports."));
            };
            if let Some(o) = s.as_object_mut() {
                o.remove("closes");
            }
            let summary = format!(
                "{} ({t}) {} · price {} · total {} {}",
                s["name"].as_str().unwrap_or(""),
                meta["date"].as_str().unwrap_or(""),
                s["price"],
                s["composite"],
                s["label"].as_str().unwrap_or("")
            );
            content(summary, json!({ "stock": s, "meta": meta }))
        }
        "stock_watchlist" => {
            let today = market_today("kr", Utc::now());
            match arg("action").unwrap_or("list") {
                "add" => match store.watch_add(
                    arg("ticker").unwrap_or_default(),
                    arg("market"),
                    arg("note"),
                    &today,
                ) {
                    Ok(v) => content(
                        format!(
                            "Added {} to the watchlist",
                            v["ticker"].as_str().unwrap_or("")
                        ),
                        v,
                    ),
                    Err(_) => error("Invalid ticker."),
                },
                "remove" => match store.watch_remove(arg("ticker").unwrap_or_default()) {
                    Ok(r) => content(
                        if r {
                            "Removed".into()
                        } else {
                            "It was not on the watchlist".into()
                        },
                        json!({ "removed": r }),
                    ),
                    Err(_) => error("Invalid ticker."),
                },
                _ => {
                    let items = store.watchlist();
                    let list: Vec<&str> =
                        items.iter().filter_map(|i| i["ticker"].as_str()).collect();
                    content(
                        format!("{} stocks: {}", items.len(), list.join(", ")),
                        json!({ "items": items }),
                    )
                }
            }
        }
        "stock_paper" => {
            let q = Quant {
                host: None,
                store: store.clone(),
                windows: false,
            };
            let (reg, paper) = (q.registry(), q.paper());
            let board = quant::board(&paper, &reg, &market_today("kr", Utc::now()));
            let active: Vec<&str> = board
                .iter()
                .filter(|m| m["status"] == "active")
                .filter_map(|m| m["id"].as_str())
                .collect();
            content(
                format!("Active models: {}", active.join(", ")),
                json!({ "models": board, "rotation": quant::rotation(&paper, &reg) }),
            )
        }
        _ => error(&format!("unknown tool {name}")),
    }
}

pub fn run() {
    if let Err(e) = store().import_json_files() {
        eprintln!("storage: {e}");
    }
    let mut out = io::stdout();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let result = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => {
                let asked = msg["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or_default();
                let version = PROTOCOLS
                    .iter()
                    .find(|v| **v == asked)
                    .copied()
                    .unwrap_or(PROTOCOLS[0]);
                json!({
                    "protocolVersion": version, "capabilities": { "tools": {} },
                    "serverInfo": { "name": "stock-quant-investing", "version": env!("CARGO_PKG_VERSION") }
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => call(
                msg["params"]["name"].as_str().unwrap_or_default(),
                &msg["params"]["arguments"],
            ),
            m => {
                let reply = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {m}") } });
                let _ = writeln!(out, "{reply}");
                let _ = out.flush();
                continue;
            }
        };
        let _ = writeln!(
            out,
            "{}",
            json!({ "jsonrpc": "2.0", "id": id, "result": result })
        );
        let _ = out.flush();
    }
}
