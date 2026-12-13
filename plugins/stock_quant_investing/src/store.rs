//! Data folder: reports/<date>-<market>.json, watchlist.json, state.json, quant/. Shared by the plugin and the MCP server.
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

pub const MARKETS: [&str; 2] = ["kr", "us"];

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn clean_ticker(t: &str) -> Result<String, String> {
    let t = t.trim();
    let ok = !t.is_empty()
        && t.len() <= 15
        && !t.starts_with(['.', '-'])
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !ok {
        return Err("error.bad_ticker".into());
    }
    Ok(t.to_ascii_uppercase())
}

pub fn guess_market(ticker: &str) -> &'static str {
    if ticker.chars().all(|c| c.is_ascii_digit()) {
        "kr"
    } else {
        "us"
    }
}

#[derive(Clone)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Store {
            dir: dir.to_path_buf(),
        }
    }

    pub fn quant_dir(&self) -> PathBuf {
        self.dir.join("quant")
    }

    fn report_path(&self, date: &str, market: &str) -> PathBuf {
        self.dir
            .join("reports")
            .join(format!("{date}-{market}.json"))
    }

    pub fn save_report(&self, rep: &Value) -> Result<PathBuf, String> {
        let date = rep["date"].as_str().ok_or("report without date")?;
        let market = rep["market"].as_str().ok_or("report without market")?;
        let path = self.report_path(date, market);
        write_atomic(&path, &serde_json::to_vec(rep).map_err(|e| e.to_string())?)?;
        Ok(path)
    }

    /// (date, market), newest first.
    pub fn reports(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = fs::read_dir(self.dir.join("reports"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let (date, market) = name.strip_suffix(".json")?.rsplit_once('-')?;
                (date.len() == 10 && MARKETS.contains(&market))
                    .then(|| (date.to_string(), market.to_string()))
            })
            .collect();
        v.sort_by(|a, b| b.cmp(a));
        v
    }

    pub fn report(&self, date: Option<&str>, market: Option<&str>) -> Option<Value> {
        let (d, m) = self
            .reports()
            .into_iter()
            .find(|(d, m)| date.is_none_or(|x| x == d) && market.is_none_or(|x| x == m))?;
        read_json(&self.report_path(&d, &m))
    }

    pub fn find_stock(&self, ticker: &str) -> Option<(Value, Value)> {
        for (d, m) in self.reports().into_iter().take(20) {
            let Some(rep) = read_json(&self.report_path(&d, &m)) else {
                continue;
            };
            if let Some(s) = rep["stocks"]
                .as_array()
                .and_then(|a| a.iter().find(|s| s["ticker"] == ticker))
            {
                let meta = json!({ "date": d, "market": m, "index": rep["index"], "data_date": rep["data_date"] });
                return Some((s.clone(), meta));
            }
        }
        None
    }

    pub fn watchlist(&self) -> Vec<Value> {
        read_json(&self.dir.join("watchlist.json"))
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    pub fn watch_add(
        &self,
        ticker: &str,
        market: Option<&str>,
        note: Option<&str>,
        today: &str,
    ) -> Result<Value, String> {
        let t = clean_ticker(ticker)?;
        let market = market
            .filter(|m| MARKETS.contains(m))
            .unwrap_or_else(|| guess_market(&t));
        let mut list = self.watchlist();
        let name = list
            .iter()
            .find(|w| w["ticker"] == t)
            .and_then(|w| w["name"].as_str().map(String::from))
            .or_else(|| {
                self.find_stock(&t)
                    .and_then(|(s, _)| s["name"].as_str().map(String::from))
            })
            .unwrap_or_else(|| t.clone());
        let added = list
            .iter()
            .find(|w| w["ticker"] == t)
            .and_then(|w| w["added"].as_str().map(String::from))
            .unwrap_or_else(|| today.to_string());
        list.retain(|w| w["ticker"] != t);
        let entry = json!({ "ticker": t, "market": market, "name": name, "added": added, "note": note.unwrap_or_default() });
        list.push(entry.clone());
        write_atomic(
            &self.dir.join("watchlist.json"),
            &serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?,
        )?;
        Ok(entry)
    }

    pub fn watch_remove(&self, ticker: &str) -> Result<bool, String> {
        let t = clean_ticker(ticker)?;
        let mut list = self.watchlist();
        let before = list.len();
        list.retain(|w| w["ticker"] != t);
        write_atomic(
            &self.dir.join("watchlist.json"),
            &serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?,
        )?;
        Ok(list.len() != before)
    }

    /// Names for watchlist entries added before any report had them.
    pub fn fill_watch_names(&self, rep: &Value) {
        let mut list = self.watchlist();
        let mut changed = false;
        for w in list.iter_mut().filter(|w| w["name"] == w["ticker"]) {
            if let Some(name) = rep["stocks"]
                .as_array()
                .and_then(|a| a.iter().find(|s| s["ticker"] == w["ticker"]))
                .and_then(|s| s["name"].as_str())
            {
                w["name"] = json!(name);
                changed = true;
            }
        }
        if changed && let Ok(bytes) = serde_json::to_vec_pretty(&list) {
            let _ = write_atomic(&self.dir.join("watchlist.json"), &bytes);
        }
    }

    pub fn state(&self) -> Value {
        read_json(&self.dir.join("state.json")).unwrap_or_else(|| json!({}))
    }

    pub fn set_last_run(&self, market: &str, date: &str) {
        let mut s = self.state();
        s["last_run"][market] = json!(date);
        if let Ok(bytes) = serde_json::to_vec_pretty(&s) {
            let _ = write_atomic(&self.dir.join("state.json"), &bytes);
        }
    }
}

/// Light rows for screens and MCP (no daily bars).
pub fn summary_rows(rep: &Value) -> Vec<Value> {
    rep["stocks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            json!({
                "rank": s["rank"], "ticker": s["ticker"], "name": s["name"], "price": s["price"],
                "currency": s["currency"], "change_pct": s["change_pct"], "market_cap": s["market_cap"],
                "signals": s["signals"], "composite": s["composite"], "label": s["label"],
                "news_summary": s["news_summary"],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sqi-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn tickers() {
        assert_eq!(clean_ticker(" brk-b "), Ok("BRK-B".into()));
        assert_eq!(clean_ticker("005930"), Ok("005930".into()));
        assert!(clean_ticker("../x").is_err());
        assert!(clean_ticker("").is_err());
        assert_eq!(guess_market("005930"), "kr");
        assert_eq!(guess_market("AAPL"), "us");
    }

    #[test]
    fn reports_and_watchlist() {
        let s = Store::new(&tmp("rw"));
        for (d, m) in [
            ("2026-12-10", "kr"),
            ("2026-12-11", "us"),
            ("2026-12-11", "kr"),
        ] {
            let rep = json!({ "date": d, "market": m, "stocks": [{ "ticker": "005930", "name": "삼성전자" }] });
            s.save_report(&rep).unwrap();
        }
        assert_eq!(s.reports()[0], ("2026-12-11".into(), "us".into()));
        assert_eq!(s.report(None, Some("kr")).unwrap()["date"], "2026-12-11");
        assert!(s.report(Some("2026-12-09"), None).is_none());
        let w = s
            .watch_add("005930", None, Some("memo"), "2026-12-12")
            .unwrap();
        assert_eq!(w["name"], "삼성전자");
        assert_eq!(w["market"], "kr");
        s.watch_add("aapl", None, None, "2026-12-13").unwrap();
        assert_eq!(s.watchlist().len(), 2);
        assert!(s.watch_remove("AAPL").unwrap());
        assert!(!s.watch_remove("AAPL").unwrap());
        s.set_last_run("kr", "2026-12-12");
        assert_eq!(s.state()["last_run"]["kr"], "2026-12-12");
    }
}
