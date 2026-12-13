use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub const METHODS: [&str; 6] = ["technical", "fundamental", "quant", "flows", "news", "rs"];

pub fn clean(v: f64) -> Value {
    if v.is_finite() {
        json!((v * 10_000.0).round() / 10_000.0)
    } else {
        Value::Null
    }
}

pub fn opt(v: Option<f64>) -> Value {
    v.map_or(Value::Null, clean)
}

pub fn sig(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f.round() as i64))
        .unwrap_or(0)
}

pub fn rsi(c: &[f64], n: usize) -> Option<f64> {
    if c.len() <= n {
        return None;
    }
    let d: Vec<f64> = c.windows(2).map(|w| w[1] - w[0]).collect();
    let nf = n as f64;
    let mut gain = d[..n].iter().map(|x| x.max(0.0)).sum::<f64>() / nf;
    let mut loss = d[..n].iter().map(|x| (-x).max(0.0)).sum::<f64>() / nf;
    for x in &d[n..] {
        gain = (gain * (nf - 1.0) + x.max(0.0)) / nf;
        loss = (loss * (nf - 1.0) + (-x).max(0.0)) / nf;
    }
    Some(if loss == 0.0 {
        100.0
    } else {
        100.0 - 100.0 / (1.0 + gain / loss)
    })
}

pub fn ema(xs: &[f64], n: usize) -> Vec<f64> {
    let k = 2.0 / (n as f64 + 1.0);
    let mut out = Vec::with_capacity(xs.len());
    for &x in xs {
        let v = out.last().map_or(x, |p: &f64| x * k + p * (1.0 - k));
        out.push(v);
    }
    out
}

pub fn sma(xs: &[f64], n: usize) -> Option<f64> {
    (n > 0 && xs.len() >= n).then(|| xs[xs.len() - n..].iter().sum::<f64>() / n as f64)
}

pub fn ret(xs: &[f64], n: usize) -> Option<f64> {
    if xs.len() <= n {
        return None;
    }
    let base = xs[xs.len() - 1 - n];
    (base != 0.0).then(|| (xs[xs.len() - 1] / base - 1.0) * 100.0)
}

pub fn technical(c: &[f64], vols: &[f64]) -> Value {
    if c.len() < 30 {
        return json!({ "signal": 0, "note": "short_history" });
    }
    let last = c[c.len() - 1];
    let macd: Vec<f64> = ema(c, 12)
        .iter()
        .zip(ema(c, 26))
        .map(|(a, b)| a - b)
        .collect();
    let signal_line = ema(&macd, 9);
    let hist = macd[macd.len() - 1] - signal_line[signal_line.len() - 1];
    let year = &c[c.len().saturating_sub(250)..];
    let hi = year.iter().copied().fold(f64::MIN, f64::max);
    let lo = year.iter().copied().fold(f64::MAX, f64::min);
    let rsi14 = rsi(c, 14);
    let (s20, s60, s120) = (sma(c, 20), sma(c, 60), sma(c, 120));
    let vol_ratio = (vols.len() > 21)
        .then(|| vols[vols.len() - 21..vols.len() - 1].iter().sum::<f64>() / 20.0)
        .filter(|avg| *avg > 0.0)
        .map(|avg| vols[vols.len() - 1] / avg);
    let mut s = 0i64;
    if let (Some(a), Some(b)) = (s20, s60) {
        if last > a && a > b {
            s += 1;
        } else if last < a && a < b {
            s -= 1;
        }
    }
    s += if hist > 0.0 { 1 } else { -1 };
    match rsi14 {
        Some(r) if r > 70.0 => s -= 1,
        Some(r) if r < 30.0 => s += 1,
        _ => {}
    }
    json!({
        "rsi14": opt(rsi14), "sma20": opt(s20), "sma60": opt(s60), "sma120": opt(s120),
        "macd": clean(macd[macd.len() - 1]), "macd_signal": clean(signal_line[signal_line.len() - 1]), "macd_hist": clean(hist),
        "pos_52w": opt((hi > lo).then(|| (last - lo) / (hi - lo) * 100.0)),
        "ret_5d": opt(ret(c, 5)), "ret_20d": opt(ret(c, 20)), "ret_60d": opt(ret(c, 60)),
        "vol_ratio_20": opt(vol_ratio), "signal": s.clamp(-2, 2),
    })
}

pub fn fundamental_signal(per: Option<f64>, pbr: Option<f64>, roe: Option<f64>) -> i64 {
    let mut s = 0;
    if let Some(per) = per {
        s += if per > 0.0 && per < 12.0 {
            1
        } else if per <= 0.0 || per > 40.0 {
            -1
        } else {
            0
        };
    }
    if let Some(pbr) = pbr {
        s += if pbr > 0.0 && pbr < 1.2 {
            1
        } else if pbr > 6.0 {
            -1
        } else {
            0
        };
    }
    if let Some(roe) = roe {
        s += if roe >= 15.0 {
            1
        } else if roe < 3.0 {
            -1
        } else {
            0
        };
    }
    s.clamp(-2, 2)
}

pub fn composite(signals: &Value) -> (i64, &'static str) {
    let total: i64 = METHODS.iter().map(|k| sig(&signals[*k]).clamp(-2, 2)).sum();
    let label = match total {
        t if t >= 5 => "strong_bull",
        t if t >= 2 => "bull",
        t if t <= -5 => "strong_bear",
        t if t <= -2 => "bear",
        _ => "neutral",
    };
    (total, label)
}

pub fn pct_signal(p: f64) -> i64 {
    if p >= 80.0 {
        2
    } else if p >= 60.0 {
        1
    } else if p < 20.0 {
        -2
    } else if p < 40.0 {
        -1
    } else {
        0
    }
}

pub fn percentiles(scores: &HashMap<String, f64>) -> HashMap<String, f64> {
    let mut v: Vec<f64> = scores.values().copied().collect();
    v.sort_by(f64::total_cmp);
    scores
        .iter()
        .map(|(k, s)| {
            let below = v.partition_point(|x| x <= s);
            (k.clone(), below as f64 / v.len() as f64 * 100.0)
        })
        .collect()
}

/// Relative strength against the index: 20/60-day excess return and the 60-day percentile signal.
pub fn relative_strength(stocks: &mut [Value], index: &[f64]) {
    for s in stocks.iter_mut() {
        let closes: Vec<f64> = closes(s);
        let excess = |n| match (ret(&closes, n), ret(index, n)) {
            (Some(a), Some(b)) => clean(a - b),
            _ => Value::Null,
        };
        s["rs"] = json!({ "vs_index_20d": excess(20), "vs_index_60d": excess(60), "pct_rank": null, "signal": 0 });
    }
    let mut vals: Vec<f64> = stocks
        .iter()
        .filter_map(|s| s["rs"]["vs_index_60d"].as_f64())
        .collect();
    vals.sort_by(f64::total_cmp);
    for s in stocks.iter_mut() {
        if let Some(v) = s["rs"]["vs_index_60d"].as_f64() {
            let p = vals.partition_point(|x| *x <= v) as f64 / vals.len() as f64 * 100.0;
            s["rs"]["pct_rank"] = json!((p * 10.0).round() / 10.0);
            s["rs"]["signal"] = json!(pct_signal(p));
        }
    }
}

pub fn closes(s: &Value) -> Vec<f64> {
    s["closes"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

/// Fills `signals`, `composite` and `label` from the six parts already on the stock.
pub fn finish(s: &mut Value, quant: Value) {
    let quant_signal = sig(&quant["signal"]);
    s["quant"] = quant;
    let mut signals = Map::new();
    signals.insert("technical".into(), json!(sig(&s["technical"]["signal"])));
    signals.insert(
        "fundamental".into(),
        json!(sig(&s["fundamental"]["signal"])),
    );
    signals.insert("quant".into(), json!(quant_signal));
    signals.insert("flows".into(), json!(sig(&s["flows"]["signal"])));
    signals.insert("news".into(), json!(sig(&s["news_sentiment"]).clamp(-2, 2)));
    signals.insert("rs".into(), json!(sig(&s["rs"]["signal"])));
    let signals = Value::Object(signals);
    let (total, label) = composite(&signals);
    s["signals"] = signals;
    s["composite"] = json!(total);
    s["label"] = json!(label);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsi_and_moving_averages() {
        let up: Vec<f64> = (1..=40).map(f64::from).collect();
        assert_eq!(rsi(&up, 14), Some(100.0));
        assert_eq!(sma(&up, 4), Some(38.5));
        assert_eq!(ret(&up, 10).map(|r| r.round()), Some(33.0));
        assert!(rsi(&up[..10], 14).is_none());
    }

    #[test]
    fn technical_signal_follows_trend() {
        let up: Vec<f64> = (0..130).map(|i| 100.0 + (i * i) as f64 / 50.0).collect();
        let t = technical(&up, &vec![1.0; 130]);
        assert_eq!(t["signal"], json!(1));
        assert_eq!(t["vol_ratio_20"], json!(1.0));
        let down: Vec<f64> = (0..130).map(|i| 1000.0 - (i * i) as f64 / 50.0).collect();
        assert_eq!(technical(&down, &[])["signal"], json!(-1));
        assert_eq!(technical(&up[..10], &[])["signal"], json!(0));
    }

    #[test]
    fn fundamental_and_composite() {
        assert_eq!(fundamental_signal(Some(8.0), Some(0.9), Some(18.0)), 2);
        assert_eq!(fundamental_signal(Some(-3.0), Some(7.0), None), -2);
        assert_eq!(fundamental_signal(None, None, None), 0);
        let s =
            json!({"technical": 2, "fundamental": 1, "quant": 2, "flows": 0, "news": 0, "rs": 0});
        assert_eq!(composite(&s), (5, "strong_bull"));
        assert_eq!(composite(&json!({"news": -2})), (-2, "bear"));
    }

    #[test]
    fn percentile_ranks() {
        let m: HashMap<String, f64> = [("a", 1.0), ("b", 2.0), ("c", 3.0), ("d", 4.0), ("e", 5.0)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let p = percentiles(&m);
        assert_eq!(p["e"], 100.0);
        assert_eq!(p["a"], 20.0);
        assert_eq!(pct_signal(p["e"]), 2);
        assert_eq!(pct_signal(p["a"]), -1);
    }
}
