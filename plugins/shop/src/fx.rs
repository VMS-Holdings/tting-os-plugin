//! Today's exchange rates: read once a day, kept by day, shown with their date when the market rests.
use crate::db;
use crate::net::{Fail, Http, Req, json};
use crate::rpc::Out;
use crate::util;
use chrono::{Duration, Utc};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub const CURRENCIES: [&str; 15] = [
    "KRW", "CNY", "USD", "JPY", "EUR", "GBP", "HKD", "TWD", "VND", "THB", "SGD", "AUD", "CAD",
    "BRL", "MXN",
];

pub fn known(cur: &str) -> bool {
    CURRENCIES.contains(&cur)
}

pub fn of_country(country: &str) -> Option<&'static str> {
    Some(match country.to_ascii_uppercase().as_str() {
        "KR" => "KRW",
        "JP" => "JPY",
        "CN" => "CNY",
        "TW" => "TWD",
        "HK" => "HKD",
        "VN" => "VND",
        "TH" => "THB",
        "SG" => "SGD",
        "AU" => "AUD",
        "CA" => "CAD",
        "GB" => "GBP",
        "BR" => "BRL",
        "MX" => "MXN",
        "AT" | "BE" | "BG" | "HR" | "CY" | "EE" | "FI" | "FR" | "DE" | "GR" | "IE" | "IT" | "LV"
        | "LT" | "LU" | "MT" | "NL" | "PT" | "SK" | "SI" | "ES" => "EUR",
        "US" | "PR" | "EC" | "SV" => "USD",
        _ => return None,
    })
}

pub fn of_lang(lang: &str) -> &'static str {
    match lang {
        "ko" => "KRW",
        "ja" => "JPY",
        "zh-Hans" => "CNY",
        "es" | "fr" => "EUR",
        "pt-BR" => "BRL",
        _ => "USD",
    }
}

/// The latest rates in one base currency.
#[derive(Debug, Clone, Default)]
pub struct Fx {
    pub base: String,
    pub day: String,
    rates: HashMap<String, f64>,
}

impl Fx {
    pub fn load(c: &Connection, base: &str) -> rusqlite::Result<Self> {
        let rows = db::all(
            c,
            "SELECT cur, rate, max(day) FROM fx_rates WHERE base = ?1 GROUP BY cur",
            [base],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )?;
        Ok(Fx {
            base: base.into(),
            day: rows.iter().map(|r| r.2.clone()).max().unwrap_or_default(),
            rates: rows.into_iter().map(|(c, v, _)| (c, v)).collect(),
        })
    }

    /// What one unit costs in the base currency. `None` until rates were read once.
    pub fn rate(&self, cur: &str) -> Option<f64> {
        if cur == self.base {
            Some(1.0)
        } else {
            self.rates.get(cur).copied()
        }
    }
}

type Days = BTreeMap<String, Vec<(String, f64)>>;

fn frankfurter(http: &dyn Http, base: &str, curs: &[&str], from: &str) -> Result<Days, Fail> {
    let url = format!(
        "https://api.frankfurter.dev/v2/rates?base={base}&quotes={}&from={from}",
        curs.join(",")
    );
    let v = json(http.send(Req::get(url))?)?;
    let mut days = Days::new();
    for r in v.as_array().ok_or(Fail::Bad)? {
        if let (Some(day), Some(cur), Some(n)) =
            (r["date"].as_str(), r["quote"].as_str(), r["rate"].as_f64())
            && n > 0.0
        {
            days.entry(day.into())
                .or_default()
                .push((cur.into(), 1.0 / n));
        }
    }
    if days.is_empty() { Err(Fail::Bad) } else { Ok(days) }
}

fn er_api(http: &dyn Http, base: &str, curs: &[&str]) -> Result<Days, Fail> {
    let v = json(http.send(Req::get(format!("https://open.er-api.com/v6/latest/{base}")))?)?;
    let day = v["time_last_update_unix"]
        .as_i64()
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .ok_or(Fail::Bad)?
        .format("%Y-%m-%d")
        .to_string();
    let rates: Vec<(String, f64)> = curs
        .iter()
        .filter_map(|c| {
            v["rates"][*c]
                .as_f64()
                .filter(|n| *n > 0.0)
                .map(|n| (c.to_string(), 1.0 / n))
        })
        .collect();
    if rates.is_empty() {
        return Err(Fail::Bad);
    }
    Ok(BTreeMap::from([(day, rates)]))
}

/// Reads the last days in `base` and keeps them. Returns how many currencies the newest day has.
pub fn read(c: &Connection, http: &dyn Http, base: &str) -> Out<usize> {
    let curs: Vec<&str> = CURRENCIES.into_iter().filter(|c| *c != base).collect();
    let from = (Utc::now() - Duration::days(14))
        .format("%Y-%m-%d")
        .to_string();
    let (days, source) = match frankfurter(http, base, &curs, &from) {
        Ok(d) => (d, "Frankfurter"),
        Err(first) => match er_api(http, base, &curs) {
            Ok(d) => (d, "ExchangeRate-API"),
            Err(_) => return Err(first.into()),
        },
    };
    let tx = c.unchecked_transaction()?;
    for (day, rates) in &days {
        for (cur, rate) in rates {
            tx.execute(
                "INSERT INTO fx_rates (base, cur, day, rate, source) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (base, cur, day) DO UPDATE SET rate = excluded.rate, source = excluded.source",
                (base, cur, day, rate, source),
            )?;
        }
    }
    db::put_setting(&tx, "fx.at", &Value::from(util::now()))?;
    tx.commit()?;
    Ok(days.values().next_back().map(Vec::len).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Mock, Resp, ok};
    use serde_json::json;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../migrations/0001_init.sql"))
            .unwrap();
        c
    }

    #[test]
    fn keeps_days_and_uses_the_newest() {
        let c = conn();
        let http = Mock::new(|r| {
            assert!(r.url.contains("base=KRW") && !r.url.contains("KRW,"));
            ok(json!([
                { "date": "2026-12-24", "base": "KRW", "quote": "CNY", "rate": 0.005 },
                { "date": "2026-12-25", "base": "KRW", "quote": "CNY", "rate": 0.004 },
            ]))
        });
        read(&c, &http, "KRW").unwrap();
        let fx = Fx::load(&c, "KRW").unwrap();
        assert_eq!((fx.rate("CNY"), fx.rate("KRW")), (Some(250.0), Some(1.0)));
        assert_eq!(fx.rate("USD"), None);
        assert_eq!(fx.day, "2026-12-25");
    }

    #[test]
    fn asks_the_second_source_when_the_first_is_down() {
        let c = conn();
        let http = Mock::new(|r| {
            if r.url.contains("frankfurter") {
                Resp { status: 503, ..Default::default() }
            } else {
                ok(json!({ "time_last_update_unix": 1798243351, "rates": { "USD": 0.0008 } }))
            }
        });
        read(&c, &http, "KRW").unwrap();
        assert_eq!(Fx::load(&c, "KRW").unwrap().rate("USD"), Some(1250.0));
    }

    #[test]
    fn keeps_the_last_rates_when_nothing_answers() {
        let c = conn();
        c.execute("INSERT INTO fx_rates VALUES ('KRW', 'USD', '2026-12-20', 1300.0, 'x')", []).unwrap();
        let http = Mock::new(|_| Resp { status: 0, ..Default::default() });
        assert_eq!(read(&c, &http, "KRW").unwrap_err().1, "error.network");
        assert_eq!(Fx::load(&c, "KRW").unwrap().rate("USD"), Some(1300.0));
    }
}
