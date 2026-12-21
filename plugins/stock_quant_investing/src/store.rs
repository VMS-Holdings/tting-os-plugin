//! The plugin's own SQLite file (`TTING_TASK_MANAGER_PLUGIN_DB`): reports, watchlist, state, quant registry and ledger.
//! The data folder keeps only external model sources and venvs (`quant/models/`). Shared by the plugin and the MCP server.
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// Schema changes, numbered like `migrations/NNNN_*.sql`. The app applies them before it starts the plugin;
/// the plugin applies any still missing so it also runs on its own (tests, older hosts).
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/0001_init.sql")];

/// The plugin's own SQLite file: `TTING_TASK_MANAGER_PLUGIN_DB` (or `host.db_path`), else `<data>/stock_quant_investing.sqlite`.
pub fn db_path(data: &Path, given: Option<&str>) -> PathBuf {
    given
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("TTING_TASK_MANAGER_PLUGIN_DB")
                .ok()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| data.join("stock_quant_investing.sqlite"))
}

fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if found >= MIGRATIONS.len() as i64 {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (n, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", n as i64 + 1)?;
    }
    tx.commit()
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Renames a JSON file the plugin used before SQLite to `<name>.migrated`.
fn retire(path: &Path) {
    let mut to = path.as_os_str().to_owned();
    to.push(".migrated");
    let _ = fs::rename(path, to);
}

#[derive(Clone)]
pub struct Store {
    pub dir: PathBuf,
    pub db: PathBuf,
}

impl Store {
    pub fn new(dir: &Path, db: &Path) -> Self {
        Store {
            dir: dir.to_path_buf(),
            db: db.to_path_buf(),
        }
    }

    /// External model sources, venvs and work folders.
    pub fn quant_dir(&self) -> PathBuf {
        self.dir.join("quant")
    }

    fn conn(&self) -> Result<Connection, String> {
        if let Some(dir) = self.db.parent() {
            fs::create_dir_all(dir).map_err(err)?;
        }
        let mut conn = Connection::open(&self.db).map_err(err)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(err)?;
        migrate(&mut conn).map_err(err)?;
        Ok(conn)
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        let text: String = self
            .conn()
            .ok()?
            .query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0))
            .ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn put(&self, key: &str, value: &Value) -> Result<(), String> {
        self.conn()?
            .execute(
                "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, value.to_string()],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Moves the JSON files of 0.1.x (`reports/<date>-<market>.json`, `watchlist.json`, `state.json`,
    /// `quant/registry.json`, `quant/paper.json`) into SQLite once, then renames each to `<name>.migrated`.
    /// Returns how many reports were imported.
    pub fn import_json_files(&self) -> Result<usize, String> {
        let reports: Vec<(String, String, PathBuf)> = fs::read_dir(self.dir.join("reports"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let (date, market) = name.strip_suffix(".json")?.rsplit_once('-')?;
                (date.len() == 10 && MARKETS.contains(&market))
                    .then(|| (date.to_string(), market.to_string(), e.path()))
            })
            .collect();
        let quant = self.quant_dir();
        let kv = [
            ("state", self.dir.join("state.json")),
            ("quant_registry", quant.join("registry.json")),
            ("quant_paper", quant.join("paper.json")),
        ];
        let watch = self.dir.join("watchlist.json");
        if reports.is_empty() && !watch.is_file() && !kv.iter().any(|(_, p)| p.is_file()) {
            return Ok(0);
        }
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        let done = tx
            .query_row("SELECT 1 FROM kv WHERE key = 'json_imported'", [], |_| {
                Ok(())
            })
            .is_ok();
        let mut imported = 0;
        if !done {
            for (date, market, path) in &reports {
                if let Some(rep) = read_json(path) {
                    imported += tx
                        .execute(
                            "INSERT OR IGNORE INTO reports (date, market, data) VALUES (?1, ?2, ?3)",
                            params![date, market, rep.to_string()],
                        )
                        .map_err(err)?;
                }
            }
            let list = read_json(&watch)
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            for (pos, w) in list.iter().enumerate() {
                if let Some(t) = w["ticker"].as_str() {
                    tx.execute(
                        "INSERT OR IGNORE INTO watchlist (ticker, pos, data) VALUES (?1, ?2, ?3)",
                        params![t, pos as i64, w.to_string()],
                    )
                    .map_err(err)?;
                }
            }
            for (key, path) in &kv {
                if let Some(v) = read_json(path) {
                    tx.execute(
                        "INSERT OR IGNORE INTO kv (key, value) VALUES (?1, ?2)",
                        params![key, v.to_string()],
                    )
                    .map_err(err)?;
                }
            }
            tx.execute(
                "INSERT INTO kv (key, value) VALUES ('json_imported', ?1)",
                [json!(chrono::Utc::now().to_rfc3339()).to_string()],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        reports
            .iter()
            .map(|(_, _, p)| p)
            .chain(std::iter::once(&watch))
            .chain(kv.iter().map(|(_, p)| p))
            .filter(|p| p.is_file())
            .for_each(|p| retire(p));
        Ok(imported)
    }

    pub fn save_report(&self, rep: &Value) -> Result<(), String> {
        let date = rep["date"].as_str().ok_or("report without date")?;
        let market = rep["market"].as_str().ok_or("report without market")?;
        self.conn()?
            .execute(
                "INSERT OR REPLACE INTO reports (date, market, data) VALUES (?1, ?2, ?3)",
                params![date, market, rep.to_string()],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// (date, market), newest first.
    pub fn reports(&self) -> Vec<(String, String)> {
        let Ok(conn) = self.conn() else {
            return vec![];
        };
        let Ok(mut stmt) =
            conn.prepare("SELECT date, market FROM reports ORDER BY date DESC, market DESC")
        else {
            return vec![];
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    fn report_at(&self, date: &str, market: &str) -> Option<Value> {
        let text: String = self
            .conn()
            .ok()?
            .query_row(
                "SELECT data FROM reports WHERE date = ?1 AND market = ?2",
                [date, market],
                |r| r.get(0),
            )
            .ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn report(&self, date: Option<&str>, market: Option<&str>) -> Option<Value> {
        let (d, m) = self
            .reports()
            .into_iter()
            .find(|(d, m)| date.is_none_or(|x| x == d) && market.is_none_or(|x| x == m))?;
        self.report_at(&d, &m)
    }

    pub fn find_stock(&self, ticker: &str) -> Option<(Value, Value)> {
        for (d, m) in self.reports().into_iter().take(20) {
            let Some(rep) = self.report_at(&d, &m) else {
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
        let Ok(conn) = self.conn() else {
            return vec![];
        };
        let Ok(mut stmt) = conn.prepare("SELECT data FROM watchlist ORDER BY pos, ticker") else {
            return vec![];
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| {
                rows.flatten()
                    .filter_map(|s| serde_json::from_str(&s).ok())
                    .collect()
            })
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
        let list = self.watchlist();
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
        let entry = json!({ "ticker": t, "market": market, "name": name, "added": added, "note": note.unwrap_or_default() });
        // Added again moves to the end, as before.
        self.conn()?
            .execute(
                "INSERT OR REPLACE INTO watchlist (ticker, pos, data)
                 VALUES (?1, (SELECT coalesce(max(pos), -1) + 1 FROM watchlist), ?2)",
                params![t, entry.to_string()],
            )
            .map_err(err)?;
        Ok(entry)
    }

    pub fn watch_remove(&self, ticker: &str) -> Result<bool, String> {
        let t = clean_ticker(ticker)?;
        self.conn()?
            .execute("DELETE FROM watchlist WHERE ticker = ?1", [t])
            .map(|n| n > 0)
            .map_err(err)
    }

    /// Names for watchlist entries added before any report had them.
    pub fn fill_watch_names(&self, rep: &Value) {
        let Ok(conn) = self.conn() else {
            return;
        };
        for mut w in self
            .watchlist()
            .into_iter()
            .filter(|w| w["name"] == w["ticker"])
        {
            if let Some(name) = rep["stocks"]
                .as_array()
                .and_then(|a| a.iter().find(|s| s["ticker"] == w["ticker"]))
                .and_then(|s| s["name"].as_str())
            {
                w["name"] = json!(name);
                let _ = conn.execute(
                    "UPDATE watchlist SET data = ?2 WHERE ticker = ?1",
                    params![w["ticker"].as_str().unwrap_or_default(), w.to_string()],
                );
            }
        }
    }

    pub fn state(&self) -> Value {
        self.get("state").unwrap_or_else(|| json!({}))
    }

    pub fn set_last_run(&self, market: &str, date: &str) {
        let mut s = self.state();
        s["last_run"][market] = json!(date);
        let _ = self.put("state", &s);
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

    fn at(dir: &Path) -> Store {
        Store::new(dir, &dir.join("stock_quant_investing.sqlite"))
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
        let s = at(&tmp("rw"));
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

    #[test]
    fn json_files_move_into_sqlite_once() {
        let dir = tmp("json-files");
        let write = |rel: &str, v: Value| {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, v.to_string()).unwrap();
        };
        write(
            "reports/2026-12-11-kr.json",
            json!({ "date": "2026-12-11", "market": "kr", "stocks": [{ "ticker": "005930", "name": "삼성전자" }] }),
        );
        write(
            "reports/2026-12-12-us.json",
            json!({ "date": "2026-12-12", "market": "us", "stocks": [] }),
        );
        write(
            "watchlist.json",
            json!([
                { "ticker": "MSFT", "market": "us", "name": "Microsoft", "added": "2026-12-01", "note": "" },
                { "ticker": "005930", "market": "kr", "name": "삼성전자", "added": "2026-12-02", "note": "memo" }
            ]),
        );
        write("state.json", json!({ "last_run": { "kr": "2026-12-11" } }));
        write("quant/registry.json", json!({ "models": [] }));
        write("quant/paper.json", json!({ "portfolios": [] }));
        fs::create_dir_all(dir.join("quant/models/owner-repo/venv")).unwrap();

        let s = at(&dir);
        assert_eq!(s.import_json_files().unwrap(), 2);
        assert_eq!(s.reports()[0], ("2026-12-12".into(), "us".into()));
        assert_eq!(s.find_stock("005930").unwrap().0["name"], "삼성전자");
        let tickers: Vec<Value> = s.watchlist().iter().map(|w| w["ticker"].clone()).collect();
        assert_eq!(tickers, [json!("MSFT"), json!("005930")]);
        assert_eq!(s.state()["last_run"]["kr"], "2026-12-11");
        assert_eq!(s.get("quant_registry").unwrap(), json!({ "models": [] }));
        assert_eq!(s.get("quant_paper").unwrap(), json!({ "portfolios": [] }));
        for f in [
            "reports/2026-12-11-kr.json",
            "reports/2026-12-12-us.json",
            "watchlist.json",
            "state.json",
            "quant/registry.json",
            "quant/paper.json",
        ] {
            assert!(!dir.join(f).exists(), "{f} left behind");
            assert!(
                dir.join(format!("{f}.migrated")).is_file(),
                "{f}.migrated missing"
            );
        }
        assert!(dir.join("quant/models/owner-repo/venv").is_dir());

        write("watchlist.json", json!([{ "ticker": "AAPL" }]));
        assert_eq!(s.import_json_files().unwrap(), 0);
        assert_eq!(s.watchlist().len(), 2);
        // Adding again moves the stock to the end.
        s.watch_add("msft", None, None, "2026-12-14").unwrap();
        let tickers: Vec<Value> = s.watchlist().iter().map(|w| w["ticker"].clone()).collect();
        assert_eq!(tickers, [json!("005930"), json!("MSFT")]);
        let _ = fs::remove_dir_all(&dir);
    }
}
