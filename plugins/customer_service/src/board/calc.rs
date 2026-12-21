//! Panel numbers from the data section: metric cards, trends, breakdowns, tables and what changed a metric.
//! Everything goes through the `Dl` trait so tests run without the app.
use crate::board::period::Range;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub trait Dl: Sync {
    fn call(&self, method: &str, args: Value) -> Result<Value, String>;
}

pub fn num(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite())
}

/// Count and sum add up across buckets and groups; averages, percentiles, SLA and ratios do not.
pub fn additive(m: &Value) -> bool {
    matches!(m["kind"].as_str(), Some("count" | "sum"))
}

pub fn find_metric<'a>(metrics: &'a [Value], key: &str) -> Option<&'a Value> {
    metrics
        .iter()
        .find(|m| m["id"] == key)
        .or_else(|| metrics.iter().find(|m| m["name"] == key))
}

fn meta(m: &Value) -> Value {
    json!({ "id": m["id"], "name": m["name"], "unit": m["unit"], "good_direction": m["good_direction"], "kind": m["kind"],
            "target": m["target"], "object": m["object"], "object_name": m["object_name"] })
}

pub fn query(
    dl: &dyn Dl,
    m: &Value,
    r: &Range,
    grain: &str,
    by: Option<&str>,
    filters: &[Value],
) -> Result<Value, String> {
    let mut args =
        json!({ "metric": m["id"], "from": r.start_ymd(), "to": r.end_ymd(), "grain": grain });
    if let Some(b) = by.filter(|b| !b.is_empty()) {
        args["by"] = json!(b);
    }
    if !filters.is_empty() {
        args["filters"] = json!(filters);
    }
    dl.call("query", args)
}

/// Change from `prev` to `cur`: percentage points for `%` units, percent otherwise. `None` when there is nothing to compare.
pub fn delta(cur: Option<f64>, prev: Option<f64>, unit: &str) -> (Option<f64>, &'static str) {
    let (Some(c), Some(p)) = (cur, prev) else {
        return (None, "pct");
    };
    if unit.trim() == "%" {
        return (Some(c - p), "pp");
    }
    if p == 0.0 {
        return (None, "pct");
    }
    (Some((c - p) / p.abs() * 100.0), "pct")
}

/// `good`, `bad` or `flat` for a change, by the metric's good direction.
pub fn tone(d: Option<f64>, good_direction: &str) -> &'static str {
    match d {
        Some(x) if x.abs() > 1e-9 => {
            if (x > 0.0) == (good_direction != "down") {
                "good"
            } else {
                "bad"
            }
        }
        _ => "flat",
    }
}

fn series_values(q: &Value) -> Vec<(String, Option<f64>)> {
    q["series"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            (
                p["t"].as_str().unwrap_or_default().to_string(),
                num(&p["value"]),
            )
        })
        .collect()
}

pub fn kpi(
    dl: &dyn Dl,
    m: &Value,
    r: &Range,
    cmp: Option<&Range>,
    grain: &str,
) -> Result<Value, String> {
    let q = query(dl, m, r, grain, None, &[])?;
    let unit = m["unit"].as_str().unwrap_or_default();
    let cur = num(&q["total"]);
    let points = series_values(&q);
    let prev = match cmp {
        Some(c) => num(&query(dl, m, c, grain, None, &[])?["total"]),
        None => None,
    };
    let (d, kind) = delta(cur, prev, unit);
    let target = num(&m["target"])
        .or_else(|| num(&q["target"]))
        .or_else(|| num(&q["sla_goal"]));
    let empty = [cur, prev]
        .iter()
        .chain(points.iter().map(|p| &p.1))
        .all(|v| v.is_none_or(|x| x == 0.0));
    Ok(json!({
        "kind": "kpi", "metric": meta(m), "value": cur, "prev": prev, "delta": d, "delta_kind": kind,
        "tone": tone(d, m["good_direction"].as_str().unwrap_or("up")),
        "target": target, "target_gap": cur.zip(target).map(|(c, t)| c - t),
        "spark": points.iter().map(|p| p.1).collect::<Vec<_>>(),
        "empty": empty,
        "from": r.start_ymd(), "to": r.end_ymd(),
    }))
}

/// Groups by `by` with their total over the range, largest first. Count and sum add the buckets; other kinds ask
/// One query per group (top `limit`) so the value is the metric over the whole range.
pub fn group_totals(
    dl: &dyn Dl,
    m: &Value,
    r: &Range,
    prop: &str,
    filters: &[Value],
    limit: usize,
) -> Result<Vec<(String, Option<f64>)>, String> {
    let q = query(dl, m, r, "month", Some(prop), filters)?;
    let mut sums: BTreeMap<String, f64> = BTreeMap::new();
    for p in q["series"].as_array().into_iter().flatten() {
        let key = match &p["by"] {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        *sums.entry(key).or_default() += num(&p["value"]).unwrap_or(0.0);
    }
    let mut ranked: Vec<(String, f64)> = sums.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    if additive(m) {
        return Ok(ranked.into_iter().map(|(k, v)| (k, Some(v))).collect());
    }
    ranked.truncate(limit);
    let exact: Vec<Result<Option<f64>, String>> = std::thread::scope(|s| {
        let jobs: Vec<_> = ranked
            .iter()
            .map(|(k, _)| {
                let mut f = filters.to_vec();
                f.push(json!({ "field": prop, "op": "eq", "values": [k] }));
                s.spawn(move || query(dl, m, r, "month", None, &f).map(|q| num(&q["total"])))
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap_or_else(|_| Err("error.query".into())))
            .collect()
    });
    let mut out = Vec::new();
    for ((k, _), v) in ranked.into_iter().zip(exact) {
        out.push((k, v?));
    }
    out.sort_by(|a, b| {
        b.1.unwrap_or(f64::MIN)
            .partial_cmp(&a.1.unwrap_or(f64::MIN))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(out)
}

pub fn trend(
    dl: &dyn Dl,
    m: &Value,
    r: &Range,
    grain: &str,
    by: &str,
    cmp: Option<&Range>,
) -> Result<Value, String> {
    let q = query(dl, m, r, grain, Some(by), &[])?;
    let mut labels: Vec<String> = series_values(&q).into_iter().map(|p| p.0).collect();
    labels.sort();
    labels.dedup();
    let idx: BTreeMap<&str, usize> = labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.as_str(), i))
        .collect();
    let mut groups: Vec<(String, Vec<Option<f64>>, f64)> = Vec::new();
    for p in q["series"].as_array().into_iter().flatten() {
        let name = if by.is_empty() {
            String::new()
        } else {
            p["by"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| p["by"].to_string())
        };
        let at = idx[p["t"].as_str().unwrap_or_default()];
        let g = match groups.iter().position(|g| g.0 == name) {
            Some(i) => i,
            None => {
                groups.push((name, vec![None; labels.len()], 0.0));
                groups.len() - 1
            }
        };
        let v = num(&p["value"]);
        groups[g].1[at] = v;
        groups[g].2 += v.unwrap_or(0.0);
    }
    groups.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    groups.truncate(6);
    let prev = match (cmp, by.is_empty()) {
        (Some(c), true) => Some(
            series_values(&query(dl, m, c, grain, None, &[])?)
                .into_iter()
                .map(|p| p.1)
                .collect::<Vec<_>>(),
        ),
        _ => None,
    };
    Ok(json!({
        "kind": "trend", "metric": meta(m), "labels": labels, "by": by,
        "series": groups.into_iter().map(|g| json!({ "name": g.0, "values": g.1 })).collect::<Vec<_>>(),
        "prev": prev, "total": q["total"], "target": num(&m["target"]).or_else(|| num(&q["target"])).or_else(|| num(&q["sla_goal"])),
        "grain": grain, "from": r.start_ymd(), "to": r.end_ymd(),
    }))
}

pub fn breakdown(
    dl: &dyn Dl,
    m: &Value,
    r: &Range,
    prop: &str,
    filters: &[Value],
    top: usize,
) -> Result<Value, String> {
    let all = group_totals(dl, m, r, prop, filters, top)?;
    let other = if additive(m) && all.len() > top {
        Some(all[top..].iter().filter_map(|g| g.1).sum::<f64>())
    } else {
        None
    };
    Ok(json!({
        "kind": "breakdown", "metric": meta(m), "prop": prop,
        "items": all.iter().take(top).map(|(k, v)| json!({ "label": k, "value": v })).collect::<Vec<_>>(),
        "other": other, "from": r.start_ymd(), "to": r.end_ymd(),
    }))
}

/// Rows are the values of `prop` (by the first metric), columns the metrics. `change` compares the first metric.
pub fn table(
    dl: &dyn Dl,
    ms: &[&Value],
    r: &Range,
    cmp: Option<&Range>,
    prop: &str,
) -> Result<Value, String> {
    let first = ms.first().ok_or("error.no_metric")?;
    let rows = group_totals(dl, first, r, prop, &[], 10)?;
    let keys: Vec<String> = rows.iter().take(10).map(|g| g.0.clone()).collect();
    let columns: Vec<Result<BTreeMap<String, Option<f64>>, String>> = std::thread::scope(|s| {
        let jobs: Vec<_> = ms[1..]
            .iter()
            .map(|m| s.spawn(move || group_totals(dl, m, r, prop, &[], 10)))
            .collect();
        jobs.into_iter()
            .map(|j| {
                j.join()
                    .unwrap_or_else(|_| Err("error.query".into()))
                    .map(|v| v.into_iter().collect())
            })
            .collect()
    });
    let prev: BTreeMap<String, Option<f64>> = match cmp {
        Some(c) => group_totals(dl, first, c, prop, &[], 10)?
            .into_iter()
            .collect(),
        None => BTreeMap::new(),
    };
    let unit = first["unit"].as_str().unwrap_or_default();
    let out_rows: Vec<Value> = rows
        .iter()
        .take(10)
        .map(|(k, v)| {
            let cells: Vec<Value> = columns
                .iter()
                .map(|c| {
                    c.as_ref()
                        .ok()
                        .and_then(|c| c.get(k).copied().flatten())
                        .map_or(Value::Null, |x| json!(x))
                })
                .collect();
            let change = cmp.and_then(|_| delta(*v, prev.get(k).copied().flatten(), unit).0);
            json!({ "label": k, "value": v, "change": change, "cells": cells })
        })
        .collect();
    let _ = keys;
    Ok(json!({
        "kind": "table", "metric": meta(first), "prop": prop,
        "columns": ms[1..].iter().zip(&columns).map(|(m, c)| json!({ "metric": meta(m), "error": c.as_ref().err() })).collect::<Vec<_>>(),
        "rows": out_rows, "from": r.start_ymd(), "to": r.end_ymd(),
    }))
}

// ---------- what changed a metric ----------

pub struct Contribution {
    pub prop: String,
    pub value: String,
    pub contrib: f64,
    pub cur: Option<f64>,
    pub prev: Option<f64>,
}

fn totals_map(v: Vec<(String, Option<f64>)>) -> BTreeMap<String, Option<f64>> {
    v.into_iter().collect()
}

fn count_definition(m: &Value) -> Value {
    json!({ "name": "count", "calc": "aggregate", "object": m["object"], "agg": "count", "filters": m["filters"], "time": m["time"], "grain": "month" })
}

fn definition_totals(
    dl: &dyn Dl,
    def: &Value,
    r: &Range,
    prop: &str,
) -> Result<BTreeMap<String, f64>, String> {
    let q = dl.call("query", json!({ "definition": def, "from": r.start_ymd(), "to": r.end_ymd(), "grain": "month", "by": prop }))?;
    let mut out = BTreeMap::new();
    for p in q["series"].as_array().into_iter().flatten() {
        let key = p["by"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| p["by"].to_string());
        *out.entry(key).or_default() += num(&p["value"]).unwrap_or(0.0);
    }
    Ok(out)
}

/// Splits the change between two periods by the values of one property.
/// Count and sum: the change of each value. Ratios: each value's numerator over the whole denominator.
/// Other kinds: each value's metric weighted by its share of records. The rows add up to the total change for count,
/// sum, ratios and averages.
pub fn contributions_for(
    dl: &dyn Dl,
    m: &Value,
    metrics: &[Value],
    r: &Range,
    p: &Range,
    prop: &str,
) -> Result<Vec<Contribution>, String> {
    let mk = |value: &str, contrib: f64, cur: Option<f64>, prev: Option<f64>| Contribution {
        prop: prop.into(),
        value: value.into(),
        contrib,
        cur,
        prev,
    };
    if additive(m) {
        let (c, pr) = (
            totals_map(group_totals(dl, m, r, prop, &[], 12)?),
            totals_map(group_totals(dl, m, p, prop, &[], 12)?),
        );
        let keys: std::collections::BTreeSet<&String> = c.keys().chain(pr.keys()).collect();
        return Ok(keys
            .into_iter()
            .map(|k| {
                let (a, b) = (c.get(k).copied().flatten(), pr.get(k).copied().flatten());
                mk(k, a.unwrap_or(0.0) - b.unwrap_or(0.0), a, b)
            })
            .collect());
    }
    let d = &m["derived"];
    if m["calc"] == "derived" && d["op"] == "ratio" {
        let a =
            find_metric(metrics, d["a"].as_str().unwrap_or_default()).ok_or("error.no_metric")?;
        let b =
            find_metric(metrics, d["b"].as_str().unwrap_or_default()).ok_or("error.no_metric")?;
        let scale = num(&d["scale"]).unwrap_or(1.0);
        let total = |x: &Value, rr: &Range| {
            query(dl, x, rr, "month", None, &[]).map(|q| num(&q["total"]).unwrap_or(0.0))
        };
        let (bc, bp) = (total(b, r)?, total(b, p)?);
        let (ac, ap) = (
            totals_map(group_totals(dl, a, r, prop, &[], 12)?),
            totals_map(group_totals(dl, a, p, prop, &[], 12)?),
        );
        let (gc, gp) = (
            totals_map(group_totals(dl, b, r, prop, &[], 12)?),
            totals_map(group_totals(dl, b, p, prop, &[], 12)?),
        );
        let keys: std::collections::BTreeSet<&String> = ac.keys().chain(ap.keys()).collect();
        let share = |x: Option<f64>, all: f64| {
            if all != 0.0 {
                x.unwrap_or(0.0) / all * scale
            } else {
                0.0
            }
        };
        let rate = |x: Option<f64>, y: Option<f64>| match (x, y) {
            (Some(x), Some(y)) if y != 0.0 => Some(x / y * scale),
            _ => None,
        };
        return Ok(keys
            .into_iter()
            .map(|k| {
                let (xc, xp) = (ac.get(k).copied().flatten(), ap.get(k).copied().flatten());
                mk(
                    k,
                    share(xc, bc) - share(xp, bp),
                    rate(xc, gc.get(k).copied().flatten()),
                    rate(xp, gp.get(k).copied().flatten()),
                )
            })
            .collect());
    }
    let def = count_definition(m);
    let (nc, np) = (
        definition_totals(dl, &def, r, prop)?,
        definition_totals(dl, &def, p, prop)?,
    );
    let (vc, vp) = (
        totals_map(group_totals(dl, m, r, prop, &[], 10)?),
        totals_map(group_totals(dl, m, p, prop, &[], 10)?),
    );
    let (tc, tp) = (nc.values().sum::<f64>(), np.values().sum::<f64>());
    let part = |n: Option<&f64>, all: f64, v: Option<f64>| match (n, v) {
        (Some(n), Some(v)) if all > 0.0 => n / all * v,
        _ => 0.0,
    };
    let keys: std::collections::BTreeSet<&String> = vc.keys().chain(vp.keys()).collect();
    Ok(keys
        .into_iter()
        .map(|k| {
            let (a, b) = (vc.get(k).copied().flatten(), vp.get(k).copied().flatten());
            mk(k, part(nc.get(k), tc, a) - part(np.get(k), tp, b), a, b)
        })
        .collect())
}

/// Rows in the direction of the total change, largest first.
pub fn rank(mut rows: Vec<Contribution>, total_change: f64, keep: usize) -> Vec<Contribution> {
    let up = total_change >= 0.0;
    rows.retain(|c| c.contrib.abs() > 1e-12);
    rows.sort_by(|a, b| {
        let (x, y) = if up {
            (b.contrib, a.contrib)
        } else {
            (a.contrib, b.contrib)
        };
        x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.truncate(keep);
    rows
}

// ---------- numbers the model may use ----------

/// Every number inside a JSON value.
pub fn numbers_in(v: &Value, out: &mut Vec<f64>) {
    match v {
        Value::Number(n) => out.extend(n.as_f64()),
        Value::Array(a) => a.iter().for_each(|x| numbers_in(x, out)),
        Value::Object(o) => o.values().for_each(|x| numbers_in(x, out)),
        Value::String(s) => out.extend(extract_numbers(s).into_iter().map(|n| n.0)),
        _ => {}
    }
}

/// Numbers written in a sentence with their decimals: `1,284`, `3.4%`, `12.85억`, `1.2K`. Dates (`12/15`, `2026-12-15`)
/// and times (`10:31`) are not numbers here.
pub fn extract_numbers(s: &str) -> Vec<(f64, usize)> {
    let c: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut text = String::new();
        while i < c.len()
            && (c[i].is_ascii_digit()
                || (c[i] == ','
                    && i + 3 < c.len() + 1
                    && c.get(i + 1).is_some_and(|x| x.is_ascii_digit()))
                || (c[i] == '.' && c.get(i + 1).is_some_and(|x| x.is_ascii_digit())))
        {
            if c[i] != ',' {
                text.push(c[i]);
            }
            i += 1;
        }
        let before = start.checked_sub(1).map(|j| c[j]);
        let after = c.get(i).copied();
        let date_like = matches!(before, Some('/' | ':'))
            || matches!(after, Some('/' | ':'))
            || (matches!(after, Some('-')) && c.get(i + 1).is_some_and(|x| x.is_ascii_digit()))
            || (matches!(before, Some('-')) && start >= 2 && c[start - 2].is_ascii_digit());
        if date_like {
            continue;
        }
        let Ok(mut v) = text.parse::<f64>() else {
            continue;
        };
        let decimals = text.split_once('.').map_or(0, |(_, f)| f.len());
        let mult = match after {
            Some('조') => 1e12,
            Some('억') => 1e8,
            Some('만') => 1e4,
            Some('K') => 1e3,
            Some('M') => 1e6,
            Some('B') => 1e9,
            _ => 1.0,
        };
        if before == Some('-') || before == Some('−') {
            v = -v;
        }
        out.push((
            v * mult,
            decimals + if mult > 1.0 { mult.log10() as usize } else { 0 },
        ));
    }
    out
}

fn matches(x: f64, decimals: usize, a: f64) -> bool {
    let (x, a) = (x.abs(), a.abs());
    if (x - a).abs() <= 0.005 * a.max(1.0) {
        return true;
    }
    let f = 10f64.powi(decimals.min(12) as i32);
    let rounded = (a * f).round() / f;
    (rounded - x).abs() < 0.5 / f + 1e-9
}

/// True when every number in `text` is one of `allowed` (as written, rounded, or within 0.5%).
/// Small whole numbers (up to 10) pass: they count things such as weeks or items.
pub fn grounded(text: &str, allowed: &[f64]) -> bool {
    extract_numbers(text).into_iter().all(|(x, d)| {
        (d == 0 && x.abs() <= 10.0 && x.fract() == 0.0) || allowed.iter().any(|a| matches(x, d, *a))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::period::parse;
    use std::collections::BTreeSet;

    /// A tiny data section: records `(date, channel, amount, refund)`, metrics count, sum, avg and a refund ratio.
    struct Fake {
        rows: Vec<(&'static str, &'static str, f64, bool)>,
        metrics: Vec<Value>,
    }

    impl Fake {
        fn new() -> Self {
            let mut rows = Vec::new();
            for (d, ch, n, refunds) in [
                ("2026-12-02", "A", 10, 1),
                ("2026-12-02", "B", 5, 0),
                ("2026-12-09", "A", 15, 3),
                ("2026-12-09", "B", 4, 0),
            ] {
                for i in 0..n {
                    rows.push((d, ch, 10.0 + i as f64, i < refunds));
                }
            }
            let m = |id: &str, kind: &str| json!({ "id": id, "name": id, "kind": kind, "calc": "aggregate", "object": "o", "unit": "", "good_direction": "up", "filters": [] });
            let mut ratio = m("rate", "derived");
            ratio["calc"] = json!("derived");
            ratio["unit"] = json!("%");
            ratio["derived"] =
                json!({ "op": "ratio", "a": "refunds", "b": "orders", "scale": 100 });
            Fake {
                rows,
                metrics: vec![
                    m("orders", "count"),
                    m("amount", "sum"),
                    m("avg", "avg"),
                    m("refunds", "count"),
                    ratio,
                ],
            }
        }

        fn agg(&self, id: &str, rows: &[&(&str, &str, f64, bool)]) -> Option<f64> {
            match id {
                "orders" | "count" => Some(rows.len() as f64),
                "refunds" => Some(rows.iter().filter(|r| r.3).count() as f64),
                "amount" => Some(rows.iter().map(|r| r.2).sum()),
                "avg" => (!rows.is_empty())
                    .then(|| rows.iter().map(|r| r.2).sum::<f64>() / rows.len() as f64),
                "rate" => {
                    let n = rows.len() as f64;
                    (n > 0.0).then(|| rows.iter().filter(|r| r.3).count() as f64 / n * 100.0)
                }
                _ => None,
            }
        }
    }

    impl Dl for Fake {
        fn call(&self, method: &str, a: Value) -> Result<Value, String> {
            assert_eq!(method, "query");
            let id = a["metric"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| "count".into());
            let (from, to) = (
                parse(a["from"].as_str().unwrap()).unwrap(),
                parse(a["to"].as_str().unwrap()).unwrap(),
            );
            let eq = a["filters"]
                .as_array()
                .and_then(|f| f.first())
                .and_then(|f| f["values"][0].as_str())
                .map(String::from);
            let rows: Vec<_> = self
                .rows
                .iter()
                .filter(|r| {
                    let d = parse(r.0).unwrap();
                    d >= from && d <= to
                })
                .filter(|r| eq.as_deref().is_none_or(|e| r.1 == e))
                .collect();
            let by = a["by"].as_str().is_some();
            let mut series = Vec::new();
            let days: BTreeSet<&str> = rows.iter().map(|r| r.0).collect();
            for d in days {
                let in_day: Vec<_> = rows.iter().copied().filter(|r| r.0 == d).collect();
                if by {
                    for ch in ["A", "B"] {
                        let g: Vec<_> = in_day.iter().copied().filter(|r| r.1 == ch).collect();
                        if !g.is_empty() {
                            series.push(json!({ "t": d, "value": self.agg(&id, &g), "by": ch }));
                        }
                    }
                } else {
                    series.push(json!({ "t": d, "value": self.agg(&id, &in_day) }));
                }
            }
            Ok(json!({ "series": series, "total": self.agg(&id, &rows) }))
        }
    }

    fn range(a: &str, b: &str) -> Range {
        Range {
            from: parse(a).unwrap(),
            to: parse(b).unwrap(),
            monthly: false,
        }
    }

    #[test]
    fn deltas_and_tones() {
        assert!((delta(Some(110.0), Some(100.0), "건").0.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(delta(Some(3.4), Some(2.5), "%").1, "pp");
        assert_eq!(delta(Some(3.0), Some(0.0), "건").0, None);
        assert_eq!(tone(Some(5.0), "down"), "bad");
        assert_eq!(tone(Some(-5.0), "down"), "good");
        assert_eq!(tone(Some(0.0), "up"), "flat");
        assert_eq!(tone(None, "up"), "flat");
    }

    #[test]
    fn cards_breakdowns_and_tables() {
        let f = Fake::new();
        let (cur, prev) = (
            range("2026-12-08", "2026-12-14"),
            range("2026-12-01", "2026-12-07"),
        );
        let k = kpi(&f, &f.metrics[0], &cur, Some(&prev), "day").unwrap();
        assert_eq!(k["value"], 19.0);
        assert_eq!(k["prev"], 15.0);
        assert!((k["delta"].as_f64().unwrap() - 26.666).abs() < 0.01);
        let b = breakdown(&f, &f.metrics[2], &cur, "ch", &[], 8).unwrap();
        assert_eq!(b["items"][0]["label"], "A");
        assert_eq!(b["items"][0]["value"], 17.0); // average of 10..24
        assert!(b["other"].is_null());
        let b = breakdown(&f, &f.metrics[0], &cur, "ch", &[], 1).unwrap();
        assert_eq!(b["other"], 4.0);
        let t = table(&f, &[&f.metrics[0], &f.metrics[1]], &cur, Some(&prev), "ch").unwrap();
        assert_eq!(t["rows"][0]["label"], "A");
        assert_eq!(t["rows"][0]["change"], 50.0);
        assert_eq!(t["rows"][1]["cells"][0], 46.0);
        let tr = trend(&f, &f.metrics[0], &cur, "day", "ch", None).unwrap();
        assert_eq!(tr["series"][0]["name"], "A");
        assert_eq!(tr["labels"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn contributions_add_up_to_the_change() {
        let f = Fake::new();
        let (cur, prev) = (
            range("2026-12-08", "2026-12-14"),
            range("2026-12-01", "2026-12-07"),
        );
        for (i, total) in [(0usize, 4.0), (4, 3.0 / 19.0 * 100.0 - 1.0 / 15.0 * 100.0)] {
            let rows = contributions_for(&f, &f.metrics[i], &f.metrics, &cur, &prev, "ch").unwrap();
            let sum: f64 = rows.iter().map(|c| c.contrib).sum();
            assert!((sum - total).abs() < 1e-9, "{i}: {sum} vs {total}");
            let ranked = rank(rows, total, 7);
            assert_eq!(ranked[0].value, "A");
        }
        let rows = contributions_for(&f, &f.metrics[2], &f.metrics, &cur, &prev, "ch").unwrap();
        let sum: f64 = rows.iter().map(|c| c.contrib).sum();
        let avg = |r: &Range| {
            f.call(
                "query",
                json!({ "metric": "avg", "from": r.start_ymd(), "to": r.end_ymd() }),
            )
            .unwrap()["total"]
                .as_f64()
                .unwrap()
        };
        assert!((sum - (avg(&cur) - avg(&prev))).abs() < 1e-9);
        let a = rows.iter().find(|c| c.value == "A").unwrap();
        assert_eq!((a.cur, a.prev), (Some(17.0), Some(14.5)));
    }

    #[test]
    fn grounded_numbers_only() {
        let allowed = [1284.0, 8.2, 3.4, 1_285_000_000.0, 0.52];
        assert!(grounded("문의 수가 1,284건으로 8.2% 늘었어요", &allowed));
        assert!(grounded("매출 12.85억원, 2주 연속", &allowed));
        assert!(grounded("12/15 이후 3.4%", &allowed));
        assert!(grounded("2026-12-15 기준 +0.52%p", &allowed));
        assert!(!grounded("문의가 1,500건", &allowed));
        assert!(!grounded("환불률 3.9%", &allowed));
        assert_eq!(extract_numbers("10:31에 -3.5"), vec![(-3.5, 1)]);
        let mut n = Vec::new();
        numbers_in(&json!({ "a": [1, 2.5], "b": "총 1,284건" }), &mut n);
        assert_eq!(n, vec![1.0, 2.5, 1284.0]);
    }
}
