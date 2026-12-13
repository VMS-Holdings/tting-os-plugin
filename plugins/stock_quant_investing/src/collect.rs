//! Naver Securities (KR) and Yahoo Finance (index, daily bars, US) unofficial endpoints.
use crate::signals::{self, clean, opt};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

// Yahoo answers 429 to browser-like long user agents and to library defaults; this short one passes.
const UA: &str = "Mozilla/5.0";
const NAVER: &str = "https://m.stock.naver.com/api";
const YAHOO1: &str = "https://query1.finance.yahoo.com";
const YAHOO2: &str = "https://query2.finance.yahoo.com";
const KEEP_CLOSES: usize = 130;
const WORKERS: usize = 6;

pub const US_CANDIDATES: &str = "AAPL MSFT NVDA GOOGL AMZN META AVGO TSLA BRK-B LLY JPM V WMT ORCL MA XOM UNH COST NFLX HD PG JNJ \
ABBV BAC KO CRM CVX AMD MRK TMUS PEP CSCO WFC ADBE ACN LIN MCD ABT IBM TMO PM GE DIS INTU QCOM NOW TXN CAT VZ AMGN \
ISRG DHR AXP GS MS PFE SPGI RTX NEE CMCSA BKNG T UBER PGR LOW AMAT UNP HON BLK SYK ETN TJX ELV COP BSX C VRTX ADP \
PLD MU LRCX MDT SCHW KLAC CB REGN PANW ANET ADI MMC BX DE SBUX GILD LMT FI KKR AMT BMY SO MO PLTR CRWD INTC CI APH \
ICE MDLZ DUK HCA SHW WM ZTS CME EQIX MCO CEG TT CTAS PH APP COIN NKE MAR CVS ORLY ABNB SNPS CDNS MCK DASH GEV SPOT \
HOOD WELL MSTR NEM";

pub struct Http {
    agent: ureq::Agent,
    yahoo: Mutex<Option<(String, String)>>,
}

#[derive(Clone, Default)]
struct Row {
    ticker: String,
    name: String,
    exchange: String,
    yf: String,
    currency: String,
    market_cap: Option<f64>,
    price: Option<f64>,
    change_pct: Option<f64>,
    traded_at: Option<String>,
    fundamental: Value,
}

#[derive(Default)]
pub struct Bars {
    pub closes: Vec<f64>,
    pub vols: Vec<f64>,
    pub last: Option<String>,
}

/// "1,234" · "+5.6%" · "5.64배" · "31,809원" · "N/A" → number.
pub fn num(v: &Value) -> Option<f64> {
    if let Some(f) = v.as_f64() {
        return f.is_finite().then_some(f);
    }
    let s: String = v
        .as_str()?
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | 'e' | 'E'))
        .collect();
    s.parse::<f64>().ok().filter(|f| f.is_finite())
}

fn raw(v: &Value) -> Option<f64> {
    num(&v["raw"]).or_else(|| num(v))
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn iso(ts: i64) -> Value {
    DateTime::from_timestamp(ts, 0).map_or(Value::Null, |d| {
        json!(d.to_rfc3339_opts(SecondsFormat::Secs, true))
    })
}

/// Headline text as shown: `&quot;` · `&#39;` · `&amp;` and other entities decoded.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "quot" => Some('"'),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Naver news time "202612140431" (KST) → RFC 3339.
fn naver_time(s: &str) -> Value {
    if s.len() < 12 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return json!(s);
    }
    json!(format!(
        "{}-{}-{}T{}:{}:00+09:00",
        &s[0..4],
        &s[4..6],
        &s[6..8],
        &s[8..10],
        &s[10..12]
    ))
}

pub fn par_map<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    thread::scope(|scope| {
        for _ in 0..workers.max(1).min(items.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    let r = f(&items[i]);
                    out.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                }
            });
        }
    });
    out.into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .into_iter()
        .map(|r| r.expect("every item mapped"))
        .collect()
}

impl Http {
    pub fn new() -> Self {
        Http {
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(20))
                .user_agent(UA)
                .build(),
            yahoo: Mutex::new(None),
        }
    }

    fn fetch(&self, url: &str, cookie: Option<&str>) -> Result<String, String> {
        let mut attempt = 0;
        loop {
            let mut req = self.agent.get(url);
            if let Some(c) = cookie.filter(|c| !c.is_empty()) {
                req = req.set("Cookie", c);
            }
            let retry = match req.call() {
                Ok(r) => return r.into_string().map_err(|e| e.to_string()),
                Err(ureq::Error::Status(code, _)) if code == 429 || code >= 500 => {
                    format!("HTTP {code}")
                }
                Err(ureq::Error::Status(code, _)) => return Err(format!("HTTP {code}")),
                Err(e) => e.to_string(),
            };
            attempt += 1;
            if attempt >= 3 {
                return Err(retry);
            }
            thread::sleep(Duration::from_millis(1200 * attempt));
        }
    }

    fn json(&self, url: &str) -> Result<Value, String> {
        serde_json::from_str(&self.fetch(url, None)?).map_err(|e| format!("bad JSON: {e}"))
    }

    fn yahoo_session(&self, renew: bool) -> Result<(String, String), String> {
        let mut slot = self.yahoo.lock().unwrap_or_else(|e| e.into_inner());
        if !renew && let Some(s) = slot.as_ref() {
            return Ok(s.clone());
        }
        let cookies = |r: &ureq::Response| {
            r.all("set-cookie")
                .iter()
                .filter_map(|c| c.split(';').next())
                .collect::<Vec<_>>()
                .join("; ")
        };
        let cookie = match self.agent.get("https://fc.yahoo.com").call() {
            Ok(r) | Err(ureq::Error::Status(_, r)) => cookies(&r),
            Err(_) => String::new(),
        };
        let crumb = self.fetch(&format!("{YAHOO2}/v1/test/getcrumb"), Some(&cookie))?;
        let crumb = crumb.trim().to_string();
        if crumb.is_empty() || crumb.len() > 64 || crumb.contains(['<', ' ']) {
            return Err("Yahoo crumb unavailable".into());
        }
        *slot = Some((cookie, crumb));
        Ok(slot.clone().expect("just set"))
    }

    fn yahoo_json(&self, url: &str) -> Result<Value, String> {
        let mut last = String::new();
        for renew in [false, true] {
            let (cookie, crumb) = self.yahoo_session(renew)?;
            let sep = if url.contains('?') { '&' } else { '?' };
            match self.fetch(
                &format!("{url}{sep}crumb={}", encode(&crumb)),
                Some(&cookie),
            ) {
                Ok(text) => {
                    return serde_json::from_str(&text).map_err(|e| format!("bad JSON: {e}"));
                }
                Err(e) if e == "HTTP 401" || e == "HTTP 403" => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    pub fn chart(&self, symbol: &str) -> Result<Bars, String> {
        let v = self.json(&format!(
            "{YAHOO1}/v8/finance/chart/{}?range=1y&interval=1d",
            encode(symbol)
        ))?;
        let r = &v["chart"]["result"][0];
        let ts = r["timestamp"].as_array().ok_or("no daily bars")?;
        let offset = r["meta"]["gmtoffset"].as_i64().unwrap_or(0);
        let quote = &r["indicators"]["quote"][0];
        let close = r["indicators"]["adjclose"][0]["adjclose"]
            .as_array()
            .or(quote["close"].as_array())
            .ok_or("no closes")?;
        let mut bars = Bars::default();
        let mut last_ts = None;
        for (i, t) in ts.iter().enumerate() {
            if let Some(c) = close.get(i).and_then(Value::as_f64) {
                bars.closes.push(c);
                bars.vols.push(quote["volume"][i].as_f64().unwrap_or(0.0));
                last_ts = t.as_i64();
            }
        }
        bars.last = last_ts
            .and_then(|t| DateTime::from_timestamp(t + offset, 0))
            .map(|d| d.date_naive().to_string());
        Ok(bars)
    }

    fn kr_universe(&self, limit: usize) -> Result<Vec<Row>, String> {
        let mut rows = Vec::new();
        for market in ["KOSPI", "KOSDAQ"] {
            for page in 1..=(limit / 100 + 1) {
                let d = self.json(&format!(
                    "{NAVER}/stocks/marketValue/{market}?page={page}&pageSize=100"
                ))?;
                for s in d["stocks"].as_array().into_iter().flatten() {
                    if s["stockEndType"] != "stock" {
                        continue;
                    }
                    let code = s["itemCode"].as_str().unwrap_or_default().to_string();
                    rows.push(Row {
                        yf: format!("{code}.{}", if market == "KOSPI" { "KS" } else { "KQ" }),
                        ticker: code,
                        name: s["stockName"].as_str().unwrap_or_default().to_string(),
                        exchange: market.into(),
                        currency: "KRW".into(),
                        market_cap: num(&s["marketValue"]).map(|v| v * 1e8),
                        price: num(&s["closePrice"]),
                        change_pct: num(&s["fluctuationsRatio"]),
                        traded_at: s["localTradedAt"].as_str().map(String::from),
                        fundamental: Value::Null,
                    });
                }
            }
        }
        rows.sort_by(|a, b| {
            b.market_cap
                .unwrap_or(0.0)
                .total_cmp(&a.market_cap.unwrap_or(0.0))
        });
        rows.dedup_by(|a, b| a.ticker == b.ticker);
        rows.truncate(limit);
        Ok(rows)
    }

    fn kr_detail(&self, row: &Row) -> (Value, Value, Vec<Value>, Vec<String>) {
        let code = &row.ticker;
        let mut errors = Vec::new();
        let fundamental = match self.json(&format!("{NAVER}/stock/{code}/integration")) {
            Ok(d) => {
                let info: HashMap<&str, &Value> = d["totalInfos"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| Some((x["code"].as_str()?, &x["value"])))
                    .collect();
                let get = |k: &str| info.get(k).and_then(|v| num(v));
                let (eps, bps) = (get("eps"), get("bps"));
                let roe = eps
                    .zip(bps)
                    .filter(|(_, b)| *b != 0.0)
                    .map(|(e, b)| e / b * 100.0);
                let (per, pbr) = (get("per"), get("pbr"));
                json!({
                    "per": opt(per), "pbr": opt(pbr), "eps": opt(eps), "bps": opt(bps), "roe": opt(roe),
                    "dividend_yield": opt(get("dividendYieldRatio")), "est_per": opt(get("cnsPer")),
                    "foreign_rate": opt(get("foreignRate")), "high_52w": opt(get("highPriceOf52Weeks")),
                    "low_52w": opt(get("lowPriceOf52Weeks")), "industry_code": d["industryCode"],
                    "signal": signals::fundamental_signal(per, pbr, roe),
                })
            }
            Err(e) => {
                errors.push(format!("{code} fundamental: {e}"));
                json!({ "signal": 0 })
            }
        };
        let flows = match self.json(&format!("{NAVER}/stock/{code}/trend?pageSize=5")) {
            Ok(t) => {
                let days = t.as_array().cloned().unwrap_or_default();
                let sum = |k: &str| days.iter().filter_map(|x| num(&x[k])).sum::<f64>();
                let (foreign, organ) = (sum("foreignerPureBuyQuant"), sum("organPureBuyQuant"));
                let sign = |v: f64| (v > 0.0) as i64 - (v < 0.0) as i64;
                json!({
                    "days": days.len(), "foreign_net": foreign, "organ_net": organ,
                    "individual_net": sum("individualPureBuyQuant"),
                    "foreign_hold_ratio": opt(days.first().and_then(|d| num(&d["foreignerHoldRatio"]))),
                    "signal": sign(foreign) + sign(organ),
                })
            }
            Err(e) => {
                errors.push(format!("{code} flows: {e}"));
                json!({ "signal": 0 })
            }
        };
        let news = match self.json(&format!("{NAVER}/news/stock/{code}?pageSize=5&page=1")) {
            Ok(n) => n
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|g| g["items"].as_array().cloned().unwrap_or_default())
                .take(5)
                .map(|i| {
                    json!({
                        "title": unescape(i["titleFull"].as_str().or(i["title"].as_str()).unwrap_or_default()),
                        "publisher": i["officeName"], "time": naver_time(i["datetime"].as_str().unwrap_or_default()),
                        "url": i["mobileNewsUrl"],
                    })
                })
                .collect(),
            Err(e) => {
                errors.push(format!("{code} news: {e}"));
                Vec::new()
            }
        };
        (fundamental, flows, news, errors)
    }

    fn us_universe(&self, limit: usize) -> Result<Vec<Row>, String> {
        let cands: Vec<&str> = US_CANDIDATES.split_whitespace().collect();
        let mut rows = Vec::new();
        for chunk in cands.chunks(50) {
            let d = self.yahoo_json(&format!(
                "{YAHOO2}/v7/finance/quote?symbols={}",
                chunk.join(",")
            ))?;
            for q in d["quoteResponse"]["result"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let Some(sym) = q["symbol"].as_str() else {
                    continue;
                };
                rows.push(Row {
                    ticker: sym.to_string(),
                    yf: sym.to_string(),
                    name: q["shortName"].as_str().unwrap_or(sym).to_string(),
                    exchange: q["fullExchangeName"].as_str().unwrap_or("US").to_string(),
                    currency: q["currency"].as_str().unwrap_or("USD").to_string(),
                    market_cap: num(&q["marketCap"]),
                    price: num(&q["regularMarketPrice"]),
                    change_pct: num(&q["regularMarketChangePercent"]),
                    traded_at: num(&q["regularMarketTime"]).and_then(|t| iso(t as i64).as_str().map(String::from)),
                    fundamental: json!({
                        "per": opt(num(&q["trailingPE"])), "fwd_per": opt(num(&q["forwardPE"])),
                        "pbr": opt(num(&q["priceToBook"])), "dividend_yield": opt(num(&q["dividendYield"])),
                    }),
                });
            }
        }
        rows.retain(|r| r.market_cap.is_some_and(|c| c > 0.0));
        rows.sort_by(|a, b| {
            b.market_cap
                .unwrap_or(0.0)
                .total_cmp(&a.market_cap.unwrap_or(0.0))
        });
        rows.truncate(limit);
        Ok(rows)
    }

    fn us_detail(&self, row: &Row) -> (Value, Value, Vec<Value>, Vec<String>) {
        let sym = &row.ticker;
        let mut errors = Vec::new();
        let mut fundamental = row.fundamental.clone();
        let mut flows = json!({ "signal": 0 });
        let url = format!(
            "{YAHOO2}/v10/finance/quoteSummary/{}?modules=financialData,defaultKeyStatistics,assetProfile",
            encode(sym)
        );
        match self.yahoo_json(&url) {
            Ok(d) => {
                let r = &d["quoteSummary"]["result"][0];
                let roe = raw(&r["financialData"]["returnOnEquity"]).map(|v| v * 100.0);
                fundamental["roe"] = opt(roe);
                fundamental["revenue_growth"] = opt(raw(&r["financialData"]["revenueGrowth"]));
                fundamental["sector"] = r["assetProfile"]["sector"].clone();
                fundamental["industry"] = r["assetProfile"]["industry"].clone();
                let short = raw(&r["defaultKeyStatistics"]["shortPercentOfFloat"]);
                flows = json!({
                    "short_pct_float": opt(short.map(|s| s * 100.0)),
                    "inst_pct": opt(raw(&r["defaultKeyStatistics"]["heldPercentInstitutions"]).map(|s| s * 100.0)),
                    "signal": if short.is_some_and(|s| s > 0.1) { -1 } else { 0 },
                });
            }
            Err(e) => errors.push(format!("{sym} summary: {e}")),
        }
        fundamental["signal"] = json!(signals::fundamental_signal(
            num(&fundamental["per"]),
            num(&fundamental["pbr"]),
            num(&fundamental["roe"]),
        ));
        let news = match self.json(&format!(
            "{YAHOO2}/v1/finance/search?q={}&newsCount=5&quotesCount=0&enableFuzzyQuery=false",
            encode(sym)
        )) {
            Ok(d) => d["news"]
                .as_array()
                .into_iter()
                .flatten()
                .take(5)
                .map(|n| {
                    json!({
                        "title": unescape(n["title"].as_str().unwrap_or_default()), "publisher": n["publisher"],
                        "time": n["providerPublishTime"].as_i64().map_or(Value::Null, iso), "url": n["link"],
                    })
                })
                .collect(),
            Err(e) => {
                errors.push(format!("{sym} news: {e}"));
                Vec::new()
            }
        };
        (fundamental, flows, news, errors)
    }

    /// Universe → per-stock details and bars → report skeleton (signals other than news and quant are set).
    pub fn collect(
        &self,
        market: &str,
        limit: usize,
        date: &str,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<Value, String> {
        let started = std::time::Instant::now();
        let rows = if market == "kr" {
            self.kr_universe(limit)?
        } else {
            self.us_universe(limit)?
        };
        if rows.is_empty() {
            return Err("error.no_stocks".into());
        }
        let index_symbol = if market == "kr" { "^KS11" } else { "^GSPC" };
        let index = self.chart(index_symbol).unwrap_or_default();
        let done = AtomicUsize::new(0);
        progress(0, rows.len());
        let details = par_map(&rows, WORKERS, |row| {
            let detail = if market == "kr" {
                self.kr_detail(row)
            } else {
                self.us_detail(row)
            };
            let bars = self.chart(&row.yf);
            progress(done.fetch_add(1, Ordering::Relaxed) + 1, rows.len());
            (detail, bars)
        });
        let mut errors: Vec<String> = Vec::new();
        let mut stocks = Vec::new();
        for (rank, (row, ((fundamental, flows, news, errs), bars))) in
            rows.iter().zip(details).enumerate()
        {
            errors.extend(errs);
            let mut bars = bars.unwrap_or_else(|e| {
                errors.push(format!("{} bars: {e}", row.ticker));
                Bars::default()
            });
            let same_day =
                row.traded_at.as_deref().map(|t| &t[..t.len().min(10)]) == bars.last.as_deref();
            if let (true, Some(p), Some(last)) = (same_day, row.price, bars.closes.last_mut()) {
                *last = p;
            }
            let technical = signals::technical(&bars.closes, &bars.vols);
            let price = row.price.or(bars.closes.last().copied());
            let keep = &bars.closes[bars.closes.len().saturating_sub(KEEP_CLOSES)..];
            stocks.push(json!({
                "rank": rank + 1, "ticker": row.ticker, "yf": row.yf, "name": row.name, "exchange": row.exchange,
                "currency": row.currency, "market_cap": opt(row.market_cap), "price": opt(price),
                "change_pct": opt(row.change_pct), "technical": technical, "fundamental": fundamental,
                "flows": flows, "news": news, "closes": keep.iter().map(|c| clean(*c)).collect::<Vec<_>>(),
            }));
        }
        signals::relative_strength(&mut stocks, &index.closes);
        let ic = &index.closes;
        Ok(json!({
            "market": market, "date": date, "data_date": index.last,
            "generated_at": Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            "index": { "symbol": index_symbol, "close": opt(ic.last().copied()), "ret_20d": opt(signals::ret(ic, 20)), "ret_60d": opt(signals::ret(ic, 60)) },
            "elapsed_s": started.elapsed().as_secs(), "errors": errors, "stocks": stocks,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_naver_numbers() {
        assert_eq!(num(&json!("179,500")), Some(179500.0));
        assert_eq!(num(&json!("-3.96")), Some(-3.96));
        assert_eq!(num(&json!("+5,994,203")), Some(5994203.0));
        assert_eq!(num(&json!("5.64배")), Some(5.64));
        assert_eq!(num(&json!("45.98%")), Some(45.98));
        assert_eq!(num(&json!("N/A")), None);
        assert_eq!(num(&json!(1.5)), Some(1.5));
        assert_eq!(raw(&json!({"raw": 0.25, "fmt": "25%"})), Some(0.25));
    }

    #[test]
    fn times_and_encoding() {
        assert_eq!(
            naver_time("202612140431"),
            json!("2026-12-14T04:31:00+09:00")
        );
        assert_eq!(encode("^KS11"), "%5EKS11");
        assert_eq!(encode("BRK-B"), "BRK-B");
        let all: Vec<&str> = US_CANDIDATES.split_whitespace().collect();
        let unique: std::collections::HashSet<&&str> = all.iter().collect();
        assert_eq!(all.len(), unique.len());
    }

    #[test]
    fn par_map_keeps_order() {
        let v: Vec<u32> = (0..50).collect();
        assert_eq!(
            par_map(&v, 4, |x| x * 2),
            (0..50).map(|x| x * 2).collect::<Vec<_>>()
        );
        assert!(par_map(&Vec::<u32>::new(), 4, |x| *x).is_empty());
    }
}
