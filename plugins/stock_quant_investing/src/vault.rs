//! Markdown report in the chosen vault: <vault>/stock/<date>/<market>.md, written in the output language.
use crate::signals::{METHODS, sig};
use crate::store::write_atomic;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

pub struct Texts {
    lang: Value,
    en: Value,
}

impl Texts {
    pub fn load(plugin_dir: &Path, lang: &str) -> Self {
        let read = |l: &str| {
            fs::read_to_string(plugin_dir.join("locales").join(format!("{l}.json")))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null)
        };
        Texts {
            lang: read(lang),
            en: read("en"),
        }
    }

    pub fn t(&self, key: &str, vars: &[(&str, String)]) -> String {
        let pointer = format!("/{}", key.replace('.', "/"));
        let mut s = self
            .lang
            .pointer(&pointer)
            .or_else(|| self.en.pointer(&pointer))
            .and_then(Value::as_str)
            .unwrap_or(key)
            .to_string();
        for (k, v) in vars {
            s = s.replace(&format!("{{{k}}}"), v);
        }
        s
    }
}

fn group(int: &str) -> String {
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn fmt_num(v: &Value, decimals: usize) -> String {
    let Some(f) = v.as_f64() else {
        return "-".into();
    };
    let s = format!("{:.*}", decimals, f.abs());
    let (int, frac) = s
        .split_once('.')
        .map_or((s.as_str(), None), |(a, b)| (a, Some(b)));
    format!(
        "{}{}{}",
        if f < 0.0 { "-" } else { "" },
        group(int),
        frac.map(|f| format!(".{f}")).unwrap_or_default()
    )
}

pub fn fmt_pct(v: &Value) -> String {
    v.as_f64().map_or("-".into(), |f| format!("{f:+.2}%"))
}

fn fmt_sig(v: &Value) -> String {
    let s = sig(v);
    if s > 0 {
        format!("+{s}")
    } else {
        s.to_string()
    }
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn yaml(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', " ")
    )
}

fn decimals(s: &Value) -> usize {
    if s["currency"] == "KRW" { 0 } else { 2 }
}

fn head(t: &Texts) -> String {
    let cols: Vec<String> = METHODS
        .iter()
        .map(|k| t.t(&format!("signal.{k}"), &[]))
        .collect();
    format!(
        "| # | {} | {} | {} | {} | {} |\n|---:|---|---:|---:|{}---|\n",
        t.t("report.stock", &[]),
        t.t("report.price", &[]),
        t.t("report.change", &[]),
        cols.join(" | "),
        t.t("report.total", &[]),
        "---:|".repeat(METHODS.len())
    )
}

fn row(s: &Value, t: &Texts) -> String {
    let ticker = s["ticker"].as_str().unwrap_or("");
    let cells: Vec<String> = METHODS.iter().map(|k| fmt_sig(&s["signals"][*k])).collect();
    format!(
        "| {} | {} `{}` | {} | {} | {} | **{}** {} |\n",
        s["rank"],
        cell(s["name"].as_str().unwrap_or(ticker)),
        ticker,
        fmt_num(&s["price"], decimals(s)),
        fmt_pct(&s["change_pct"]),
        cells.join(" | "),
        fmt_sig(&s["composite"]),
        t.t(
            &format!("label.{}", s["label"].as_str().unwrap_or("neutral")),
            &[]
        )
    )
}

fn detail(s: &Value, market: &str, t: &Texts) -> String {
    let (te, f, fl, rs) = (&s["technical"], &s["fundamental"], &s["flows"], &s["rs"]);
    let d = decimals(s);
    let mut md = format!(
        "### {} ({})\n\n",
        s["name"].as_str().unwrap_or(""),
        s["ticker"].as_str().unwrap_or("")
    );
    let line = |key: &str, body: String| {
        format!(
            "- {} {}: {}\n",
            t.t(&format!("signal.{key}"), &[]),
            fmt_sig(&s["signals"][key]),
            body
        )
    };
    md += &line(
        "technical",
        format!(
            "RSI14 {} · MACD {} · SMA20/60/120 {} / {} / {} · {} {}%",
            fmt_num(&te["rsi14"], 1),
            fmt_num(&te["macd_hist"], 2),
            fmt_num(&te["sma20"], d),
            fmt_num(&te["sma60"], d),
            fmt_num(&te["sma120"], d),
            t.t("report.pos_52w", &[]),
            fmt_num(&te["pos_52w"], 0)
        ),
    );
    md += &line(
        "fundamental",
        format!(
            "PER {} · PBR {} · ROE {}%",
            fmt_num(&f["per"], 2),
            fmt_num(&f["pbr"], 2),
            fmt_num(&f["roe"], 1)
        ),
    );
    let models: Vec<String> = s["quant"]["models"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| format!("{k} {}", fmt_num(&v["pct"], 0)))
                .collect()
        })
        .unwrap_or_default();
    md += &line(
        "quant",
        if models.is_empty() {
            "-".into()
        } else {
            models.join(" · ")
        },
    );
    md += &line(
        "flows",
        if market == "kr" {
            t.t(
                "report.flows_kr",
                &[
                    ("days", fl["days"].to_string()),
                    ("foreign", fmt_num(&fl["foreign_net"], 0)),
                    ("organ", fmt_num(&fl["organ_net"], 0)),
                ],
            )
        } else {
            t.t(
                "report.flows_us",
                &[
                    ("short", fmt_num(&fl["short_pct_float"], 2)),
                    ("inst", fmt_num(&fl["inst_pct"], 1)),
                ],
            )
        },
    );
    md += &line(
        "news",
        s["news_summary"].as_str().unwrap_or("-").to_string(),
    );
    md += &line(
        "rs",
        t.t(
            "report.rs",
            &[
                ("d20", fmt_num(&rs["vs_index_20d"], 2)),
                ("d60", fmt_num(&rs["vs_index_60d"], 2)),
            ],
        ),
    );
    for n in s["news"].as_array().into_iter().flatten() {
        let title = n["title_tr"].as_str().or(n["title"].as_str()).unwrap_or("");
        match n["url"]
            .as_str()
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        {
            Some(url) => md += &format!("  - [{}]({url})\n", cell(title).replace(['[', ']'], "")),
            None => md += &format!("  - {}\n", cell(title)),
        }
    }
    md.push('\n');
    md
}

pub fn render(rep: &Value, watch: &[Value], t: &Texts) -> String {
    let date = rep["date"].as_str().unwrap_or("");
    let market = rep["market"].as_str().unwrap_or("kr");
    let stocks: Vec<&Value> = rep["stocks"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let ix = &rep["index"];
    let market_name = t.t(&format!("market.{market}"), &[]);
    let mut md = format!(
        "---\ntype: stock-daily\ntitle: {}\nmarket: {market}\ndate: {date}\ndata_date: {}\ngenerated_at: {}\n---\n",
        yaml(&t.t(
            "report.title",
            &[
                ("market", market_name.clone()),
                ("count", stocks.len().to_string()),
                ("date", date.into())
            ]
        )),
        rep["data_date"].as_str().unwrap_or(""),
        rep["generated_at"].as_str().unwrap_or("")
    );
    md += &format!(
        "# {}\n\n{}\n\n",
        t.t(
            "report.title",
            &[
                ("market", market_name),
                ("count", stocks.len().to_string()),
                ("date", date.into())
            ]
        ),
        t.t(
            "report.index",
            &[
                ("symbol", ix["symbol"].as_str().unwrap_or("").to_string()),
                ("close", fmt_num(&ix["close"], 2)),
                ("d20", fmt_pct(&ix["ret_20d"])),
                ("d60", fmt_pct(&ix["ret_60d"])),
                (
                    "data_date",
                    rep["data_date"].as_str().unwrap_or("-").to_string()
                ),
            ],
        )
    );
    let mine: Vec<&Value> = stocks
        .iter()
        .copied()
        .filter(|s| watch.iter().any(|w| w["ticker"] == s["ticker"]))
        .collect();
    let table = |title: &str, rows: &[&Value]| {
        let mut out = format!("## {title}\n\n{}", head(t));
        for s in rows {
            out += &row(s, t);
        }
        out.push('\n');
        out
    };
    if !mine.is_empty() {
        md += &table(&t.t("report.watchlist", &[]), &mine);
    }
    let mut sorted = stocks.clone();
    sorted.sort_by_key(|s| -sig(&s["composite"]));
    md += &table(
        &t.t("report.top", &[]),
        &sorted.iter().take(10).copied().collect::<Vec<_>>(),
    );
    md += &table(
        &t.t("report.bottom", &[]),
        &sorted.iter().rev().take(10).copied().collect::<Vec<_>>(),
    );
    if let Some(q) = rep["quant_models"].as_array().filter(|a| !a.is_empty()) {
        md += &format!(
            "## {}\n\n| {} | {} | {} |\n|---|---|---:|\n",
            t.t("report.quant", &[]),
            t.t("report.model", &[]),
            t.t("report.status", &[]),
            t.t("report.ret_2w", &[])
        );
        for m in q {
            md += &format!(
                "| {} | {} | {} |\n",
                cell(m["id"].as_str().unwrap_or("")),
                t.t(
                    &format!("status.{}", m["status"].as_str().unwrap_or("new")),
                    &[]
                ),
                fmt_pct(&m["ret_2w"])
            );
        }
        md.push('\n');
    }
    md += &table(&t.t("report.all", &[]), &stocks);
    if !mine.is_empty() {
        md += &format!("## {}\n\n", t.t("report.details", &[]));
        for s in &mine {
            md += &detail(s, market, t);
        }
    }
    if let Some(e) = rep["errors"].as_array().filter(|a| !a.is_empty()) {
        let list: Vec<&str> = e.iter().filter_map(Value::as_str).take(10).collect();
        md += &format!(
            "> {}: {}\n",
            t.t("report.errors", &[("count", e.len().to_string())]),
            cell(&list.join("; "))
        );
    }
    md
}

pub fn write(vault: &Path, rep: &Value, watch: &[Value], t: &Texts) -> Result<PathBuf, String> {
    let date = rep["date"].as_str().ok_or("report without date")?;
    let market = rep["market"].as_str().ok_or("report without market")?;
    let path = vault.join("stock").join(date).join(format!("{market}.md"));
    write_atomic(&path, render(rep, watch, t).as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers() {
        assert_eq!(fmt_num(&json!(1234567.891), 2), "1,234,567.89");
        assert_eq!(fmt_num(&json!(-1234.0), 0), "-1,234");
        assert_eq!(fmt_num(&json!(12.0), 0), "12");
        assert_eq!(fmt_num(&Value::Null, 0), "-");
        assert_eq!(fmt_pct(&json!(1.5)), "+1.50%");
    }

    #[test]
    fn renders_tables_and_watchlist() {
        let t = Texts {
            lang: Value::Null,
            en: json!({ "report": { "title": "{market} top {count} · {date}" }, "label": { "bull": "Bullish" } }),
        };
        let s = json!({
            "rank": 1, "ticker": "005930", "name": "A|B", "price": 179500.0, "currency": "KRW", "change_pct": -3.96,
            "signals": { "technical": 1, "fundamental": 1, "quant": 0, "flows": 0, "news": 0, "rs": 0 },
            "composite": 2, "label": "bull", "news": [{ "title": "t", "url": "javascript:x" }],
        });
        let rep = json!({ "date": "2026-12-14", "market": "kr", "stocks": [s], "index": {}, "errors": ["x"] });
        let md = render(&rep, &[json!({ "ticker": "005930" })], &t);
        assert!(md.contains("# market.kr top 1 · 2026-12-14"));
        assert!(md.contains(
            "| 1 | A\\|B `005930` | 179,500 | -3.96% | +1 | +1 | 0 | 0 | 0 | 0 | **+2** Bullish |"
        ));
        assert!(md.contains("### A|B (005930)"));
        assert!(md.contains("  - t\n"));
        assert!(!md.contains("javascript"));
    }
}
