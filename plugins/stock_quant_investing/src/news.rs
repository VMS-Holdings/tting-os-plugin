//! Headline summary, tone and translation per stock through host.model_json.
use crate::collect::par_map;
use crate::host::Host;
use serde_json::{Value, json};
use std::time::Duration;

const CHUNK: usize = 15;
const PARALLEL: usize = 3;

pub fn language_name(lang: &str) -> &'static str {
    match lang {
        "ja" => "Japanese",
        "zh-Hans" => "Simplified Chinese",
        "ko" => "Korean",
        "es" => "Spanish",
        "fr" => "French",
        "pt-BR" => "Brazilian Portuguese",
        _ => "English",
    }
}

fn system_prompt(lang: &str) -> String {
    let name = language_name(lang);
    let limit = if matches!(lang, "ja" | "zh-Hans" | "ko") {
        "120 characters"
    } else {
        "220 characters"
    };
    format!(
        "You write the news part of a daily stock report. The input is a JSON list of stocks; each has recent headline titles with publisher and time.\n\
For every stock return:\n\
- summary: one or two sentences in {name}, at most {limit}, based only on the headlines. Do not add facts, figures or forecasts the titles do not state. If no headline is about the company, say so briefly in {name}.\n\
- sentiment: the headlines' tone for the share price, an integer from -2 (very negative) to 2 (very positive); 0 when unclear.\n\
- titles: every headline title in {name}, same order and count as the input. Keep company names and tickers as written. Copy a title unchanged when it is already in {name}.\n\
Return one item per input stock, with the input ticker."
    )
}

fn schema() -> Value {
    json!({
        "type": "object", "required": ["items"], "additionalProperties": false,
        "properties": { "items": { "type": "array", "items": {
            "type": "object", "required": ["ticker", "summary", "sentiment", "titles"], "additionalProperties": false,
            "properties": {
                "ticker": { "type": "string" }, "summary": { "type": "string" },
                "sentiment": { "type": "integer", "minimum": -2, "maximum": 2 },
                "titles": { "type": "array", "items": { "type": "string" } }
            }
        } } }
    })
}

/// Adds news_summary, news_sentiment and title_tr to stocks with headlines. Returns (cost in USD, errors).
pub fn summarize(host: &Host, model: &str, lang: &str, stocks: &mut [Value]) -> (f64, Vec<String>) {
    let idx: Vec<usize> = (0..stocks.len())
        .filter(|i| stocks[*i]["news"].as_array().is_some_and(|a| !a.is_empty()))
        .collect();
    let chunks: Vec<Vec<Value>> = idx
        .chunks(CHUNK)
        .map(|c| {
            c.iter()
                .map(|i| {
                    let s = &stocks[*i];
                    let headlines: Vec<Value> = s["news"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|n| json!({ "title": n["title"], "publisher": n["publisher"], "time": n["time"] }))
                        .collect();
                    json!({ "ticker": s["ticker"], "name": s["name"], "headlines": headlines })
                })
                .collect()
        })
        .collect();
    let system = system_prompt(lang);
    let replies = par_map(&chunks, PARALLEL, |input| {
        let mut params = json!({ "system": system, "input": Value::Array(input.clone()).to_string(), "schema": schema(), "timeout_s": 240 });
        if model == "auto" {
            params["role"] = json!("batch");
        } else {
            params["model"] = json!(model);
        }
        host.ask("host.model_json", params, Duration::from_secs(270))
    });
    let mut cost = 0.0;
    let mut errors = Vec::new();
    for reply in replies {
        let reply = match reply {
            Ok(r) => r,
            Err(e) => {
                errors.push(format!("news: {e}"));
                continue;
            }
        };
        cost += reply["cost_usd"].as_f64().unwrap_or(0.0);
        for it in reply["value"]["items"].as_array().into_iter().flatten() {
            let Some(s) = stocks.iter_mut().find(|s| s["ticker"] == it["ticker"]) else {
                continue;
            };
            s["news_summary"] = it["summary"].clone();
            s["news_sentiment"] = json!(it["sentiment"].as_i64().unwrap_or(0).clamp(-2, 2));
            let titles = it["titles"].as_array().cloned().unwrap_or_default();
            if let Some(news) = s["news"].as_array_mut() {
                for (n, t) in news.iter_mut().zip(titles) {
                    if t.as_str().is_some_and(|t| !t.is_empty()) && t != n["title"] {
                        n["title_tr"] = t;
                    }
                }
            }
        }
    }
    (cost, errors)
}
