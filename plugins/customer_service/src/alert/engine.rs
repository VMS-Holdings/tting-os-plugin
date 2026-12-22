//! Rule evaluation without I/O: time zones and check slots, metric buckets, anomaly and threshold tests,
//! messages. Metric values come through the `Metrics` trait (the data section in the app, a fake in tests).
use crate::alert::model::*;
use crate::text::Texts;
use crate::util::format_value;
use crate::util::{short_number, signed_pct};
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, Offset, Timelike, Utc,
};
use chrono_tz::Tz;
use serde_json::{Value, json};
use std::collections::HashMap;

pub trait Metrics {
    /// `query` of the data section.
    fn query(&self, args: Value) -> Result<Value, String>;
    /// `metric` of the data section (id or name).
    fn metric(&self, id: &str) -> Result<Value, String>;
}

/// Three summary lines for a report. `None` falls back to the metric lines.
pub trait Summarizer {
    fn summarize(&self, rule: &Rule, items: &[Item], lang: &str) -> Option<Vec<String>>;
}

#[cfg(test)]
pub struct NoSummary;
#[cfg(test)]
impl Summarizer for NoSummary {
    fn summarize(&self, _: &Rule, _: &[Item], _: &str) -> Option<Vec<String>> {
        None
    }
}

// ---------- time zones ----------

#[derive(Clone, Copy, Debug)]
pub enum Zone {
    Local,
    Tz(Tz),
}

impl Zone {
    pub fn parse(name: &str) -> Zone {
        name.trim()
            .parse::<Tz>()
            .map(Zone::Tz)
            .unwrap_or(Zone::Local)
    }

    pub fn local(&self, utc: DateTime<Utc>) -> NaiveDateTime {
        match self {
            Zone::Local => utc.with_timezone(&Local).naive_local(),
            Zone::Tz(tz) => utc.with_timezone(tz).naive_local(),
        }
    }

    pub fn offset_minutes(&self, utc: DateTime<Utc>) -> i32 {
        match self {
            Zone::Local => utc.with_timezone(&Local).offset().fix().local_minus_utc() / 60,
            Zone::Tz(tz) => utc.with_timezone(tz).offset().fix().local_minus_utc() / 60,
        }
    }

    pub fn name(&self) -> String {
        match self {
            Zone::Local => local_zone_name(),
            Zone::Tz(tz) => tz.name().to_string(),
        }
    }
}

pub fn local_zone_name() -> String {
    iana_time_zone::get_timezone()
        .ok()
        .filter(|n| n.parse::<Tz>().is_ok())
        .unwrap_or_default()
}

/// `UTC+9`, `UTC-3:30`, `UTC`.
pub fn utc_label(minutes: i32) -> String {
    if minutes == 0 {
        return "UTC".into();
    }
    let sign = if minutes > 0 { '+' } else { '-' };
    let m = minutes.abs();
    if m % 60 == 0 {
        format!("UTC{sign}{}", m / 60)
    } else {
        format!("UTC{sign}{}:{:02}", m / 60, m % 60)
    }
}

fn time_of(s: &str) -> NaiveTime {
    NaiveTime::parse_from_str(s, "%H:%M")
        .unwrap_or_else(|_| NaiveTime::from_hms_opt(9, 0, 0).expect("valid"))
}

/// The check slot a rule is in at this local time, or `None` when it is not due.
/// Hourly: `YYYY-MM-DDTHH` inside the window. Daily, weekday and weekly: the date once the time has passed.
pub fn slot(rule: &Rule, local: NaiveDateTime) -> Option<String> {
    let date = local.date();
    let wd = date.weekday().number_from_monday();
    match rule.check.as_str() {
        "hourly" => {
            let hour = NaiveTime::from_hms_opt(local.hour(), 0, 0)?;
            let (from, to) = (time_of(&rule.window_from), time_of(&rule.window_to));
            let inside = if from <= to {
                hour >= from.with_minute(0)? && hour <= to
            } else {
                hour >= from.with_minute(0)? || hour <= to
            };
            inside.then(|| local.format("%Y-%m-%dT%H").to_string())
        }
        "daily" => (local.time() >= time_of(&rule.time)).then(|| date.to_string()),
        "weekdays" => (wd <= 5 && local.time() >= time_of(&rule.time)).then(|| date.to_string()),
        "weekly" => {
            (wd == rule.weekday && local.time() >= time_of(&rule.time)).then(|| date.to_string())
        }
        "instant" => Some(local.format("%Y-%m-%dT%H:%M").to_string()),
        "monthly" => {
            (date.day() == 1 && local.time() >= time_of(&rule.time)).then(|| date.to_string())
        }
        "quarterly" => (date.day() == 1
            && date.month0().is_multiple_of(3)
            && local.time() >= time_of(&rule.time))
        .then(|| date.to_string()),
        _ => None,
    }
}

// ---------- buckets ----------

pub fn bucket_start(grain: &str, local: NaiveDateTime) -> NaiveDateTime {
    let date = local.date();
    match grain {
        "hour" => date.and_hms_opt(local.hour(), 0, 0).expect("valid"),
        "week" => (date - Duration::days(date.weekday().num_days_from_monday() as i64))
            .and_hms_opt(0, 0, 0)
            .expect("valid"),
        "month" => date
            .with_day(1)
            .expect("day 1")
            .and_hms_opt(0, 0, 0)
            .expect("valid"),
        _ => date.and_hms_opt(0, 0, 0).expect("valid"),
    }
}

pub fn step(grain: &str, at: NaiveDateTime, n: i64) -> NaiveDateTime {
    match grain {
        "hour" => at + Duration::hours(n),
        "week" => at + Duration::days(7 * n),
        "month" => crate::board::period::shift_months(at.date(), n as i32).and_time(at.time()),
        _ => at + Duration::days(n),
    }
}

/// The bucket key the data section puts in `t`.
pub fn key(grain: &str, at: NaiveDateTime) -> String {
    if grain == "hour" {
        at.format("%Y-%m-%dT%H:00").to_string()
    } else {
        at.format("%Y-%m-%d").to_string()
    }
}

/// The last bucket that has ended at this local time.
pub fn last_complete(grain: &str, local: NaiveDateTime) -> NaiveDateTime {
    step(grain, bucket_start(grain, local), -1)
}

fn date_of(at: NaiveDateTime) -> NaiveDate {
    at.date()
}

// ---------- statistics ----------

pub fn mean_sd(values: &[f64]) -> (f64, f64) {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    if values.len() < 2 {
        return (mean, 0.0);
    }
    let var = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, var.sqrt())
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Fire(Basis, f64),
    Calm(Basis, f64),
    NoData,
    NotEnough,
}

pub fn min_baseline(n: u32) -> usize {
    (n as usize).clamp(2, 3)
}

/// Anomaly test of the bucket `at` against the `rule.baseline` buckets before it.
pub fn anomaly(rule: &Rule, points: &HashMap<String, f64>, at: NaiveDateTime) -> Verdict {
    let Some(&x) = points.get(&key(&rule.grain, at)) else {
        return Verdict::NoData;
    };
    let base: Vec<f64> = (1..=rule.baseline as i64)
        .filter_map(|k| {
            points
                .get(&key(&rule.grain, step(&rule.grain, at, -k)))
                .copied()
        })
        .collect();
    if base.len() < min_baseline(rule.baseline) {
        return Verdict::NotEnough;
    }
    let (mean, sd) = mean_sd(&base);
    let change = if mean != 0.0 {
        Some((x - mean) / mean.abs() * 100.0)
    } else {
        None
    };
    let z = if sd > 0.0 {
        Some((x - mean) / sd)
    } else if x == mean {
        Some(0.0)
    } else {
        None
    };
    let fire = if rule.method == "percent" {
        match change {
            Some(c) if rule.value < 0.0 => c <= rule.value,
            Some(c) => c >= rule.value,
            None => false,
        }
    } else {
        let up = z.map(|z| z >= rule.value).unwrap_or(x > mean);
        let down = z.map(|z| z <= -rule.value).unwrap_or(x < mean);
        match rule.direction.as_str() {
            "up" => up,
            "down" => down,
            _ => up || down,
        }
    };
    let basis = Basis {
        method: rule.method.clone(),
        limit: rule.value,
        mean: Some(mean),
        sd: Some(sd),
        n: base.len(),
        change_pct: change,
        z,
        direction: rule.direction.clone(),
    };
    if fire {
        Verdict::Fire(basis, x)
    } else {
        Verdict::Calm(basis, x)
    }
}

pub fn threshold(rule: &Rule, points: &HashMap<String, f64>, at: NaiveDateTime) -> Verdict {
    let Some(&x) = points.get(&key(&rule.grain, at)) else {
        return Verdict::NoData;
    };
    let fire = if rule.op == "lt" {
        x < rule.value
    } else {
        x > rule.value
    };
    let basis = Basis {
        method: rule.op.clone(),
        limit: rule.value,
        ..Default::default()
    };
    if fire {
        Verdict::Fire(basis, x)
    } else {
        Verdict::Calm(basis, x)
    }
}

fn verdict(rule: &Rule, points: &HashMap<String, f64>, at: NaiveDateTime) -> Verdict {
    if rule.kind == "anomaly" {
        anomaly(rule, points, at)
    } else {
        threshold(rule, points, at)
    }
}

// ---------- metric values ----------

pub struct Meta {
    pub id: String,
    pub name: String,
    pub unit: String,
    pub good_direction: String,
    pub target: Option<f64>,
}

fn meta(m: &dyn Metrics, id: &str) -> Result<Meta, String> {
    let v = m.metric(id)?;
    Ok(Meta {
        id: v["id"].as_str().unwrap_or(id).to_string(),
        name: v["name"].as_str().unwrap_or(id).to_string(),
        unit: v["unit"].as_str().unwrap_or_default().to_string(),
        good_direction: v["good_direction"].as_str().unwrap_or("up").to_string(),
        target: v["target"].as_f64(),
    })
}

/// Values by bucket key for buckets `from..=to` (local), with the rule's filters.
fn series(
    m: &dyn Metrics,
    metric: &str,
    grain: &str,
    filters: &[Filter],
    from: NaiveDateTime,
    to: NaiveDateTime,
) -> Result<Vec<(String, f64)>, String> {
    // `to` is inclusive in days, so the last bucket must reach its own last day (Sunday for weeks).
    let last_day = date_of(step(grain, to, 1) - Duration::seconds(1));
    let mut args = json!({ "metric": metric, "grain": grain, "from": date_of(from).to_string(), "to": last_day.to_string() });
    if !filters.is_empty() {
        args["filters"] = serde_json::to_value(filters).unwrap_or_default();
    }
    let r = m.query(args)?;
    let (lo, hi) = (key(grain, from), key(grain, to));
    let mut out: Vec<(String, f64)> = r["series"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|p| p.get("by").is_none_or(Value::is_null))
                .filter_map(|p| Some((p["t"].as_str()?.to_string(), p["value"].as_f64()?)))
                .filter(|(t, _)| *t >= lo && *t <= hi)
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    // Counts and sums come back as 0 for buckets before the data starts. Those are not values.
    let first = out.iter().position(|(_, v)| *v != 0.0).unwrap_or(out.len());
    out.drain(..first);
    Ok(out)
}

// ---------- messages ----------

pub struct Writer<'a> {
    pub texts: &'a Texts,
    pub lang: &'a str,
}

impl Writer<'_> {
    pub fn t(&self, key: &str, vars: &[(&str, String)]) -> String {
        self.texts.t(self.lang, key, vars)
    }

    pub fn value(&self, v: f64, unit: &str) -> String {
        format_value(v, unit, self.lang)
    }

    pub fn metric_label(&self, name: &str, filters: &[Filter]) -> String {
        let shown: Vec<String> = filters
            .iter()
            .filter(|f| ["eq", "in"].contains(&f.op.as_str()))
            .flat_map(|f| f.values.clone())
            .collect();
        if shown.is_empty() {
            return name.to_string();
        }
        self.t(
            "msg.filtered",
            &[("metric", name.to_string()), ("filter", shown.join(", "))],
        )
    }

    pub fn baseline(&self, grain: &str, n: u32) -> String {
        self.t(&format!("msg.base_{grain}"), &[("n", n.to_string())])
    }

    pub fn watch_text(&self, rule: &Rule, item: &Item, basis: &Basis) -> String {
        let metric = self.metric_label(&item.name, &rule.filters);
        let value = item
            .value
            .map(|v| self.value(v, &item.unit))
            .unwrap_or_else(|| "-".into());
        if rule.kind == "threshold" {
            let key = if basis.method == "lt" {
                "msg.threshold_lt"
            } else {
                "msg.threshold_gt"
            };
            return self.t(
                key,
                &[
                    ("metric", metric),
                    ("value", value),
                    ("limit", self.value(basis.limit, &item.unit)),
                ],
            );
        }
        let base = self.baseline(&rule.grain, rule.baseline);
        match (basis.change_pct, basis.method.as_str(), basis.z) {
            (Some(c), "stddev", Some(z)) => self.t(
                "msg.anomaly_z",
                &[
                    ("metric", metric),
                    ("value", value),
                    ("base", base),
                    ("change", signed_pct(c)),
                    ("z", short_number(z.abs())),
                ],
            ),
            (Some(c), _, _) => self.t(
                "msg.anomaly",
                &[
                    ("metric", metric),
                    ("value", value),
                    ("base", base),
                    ("change", signed_pct(c)),
                ],
            ),
            _ => self.t(
                "msg.anomaly_mean",
                &[
                    ("metric", metric),
                    ("value", value),
                    ("base", base),
                    (
                        "mean",
                        basis
                            .mean
                            .map(|m| self.value(m, &item.unit))
                            .unwrap_or_default(),
                    ),
                ],
            ),
        }
    }

    pub fn item_line(&self, item: &Item, grain: &str) -> String {
        let Some(v) = item.value else {
            return self.t("msg.item_none", &[("metric", item.name.clone())]);
        };
        let value = self.value(v, &item.unit);
        match item.change_pct {
            Some(c) => self.t(
                &format!("msg.item_{grain}"),
                &[
                    ("metric", item.name.clone()),
                    ("value", value),
                    ("change", signed_pct(c)),
                ],
            ),
            None => self.t(
                "msg.item",
                &[("metric", item.name.clone()), ("value", value)],
            ),
        }
    }

    pub fn at_label(&self, at: NaiveDateTime) -> String {
        self.t(
            "msg.at",
            &[(
                "time",
                format!("{}/{} {}", at.month(), at.day(), at.format("%H:%M")),
            )],
        )
    }
}

// ---------- evaluation ----------

pub struct Outcome {
    /// `alert`, `ok`, `sent`, `no_data`, `not_enough`, `error`.
    pub outcome: String,
    pub period: String,
    pub alert: Option<Alert>,
    pub error: Option<String>,
}

fn new_alert(rule: &Rule, zone: Zone, period: String, now: DateTime<Utc>) -> Alert {
    Alert {
        rule: rule.id.clone(),
        rule_name: rule.name.clone(),
        kind: rule.kind.clone(),
        at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        period,
        status: "new".into(),
        filters: rule.filters.clone(),
        grain: rule.grain.clone(),
        baseline: rule.baseline,
        title: rule.name.clone(),
        timezone: zone.name(),
        ..Default::default()
    }
}

/// Evaluates a rule at `now`. Anomaly and threshold rules look at the last bucket that has ended;
/// scheduled and report rules always produce an alert for the slot.
pub fn evaluate(
    rule: &Rule,
    m: &dyn Metrics,
    w: &Writer,
    sum: &dyn Summarizer,
    now: DateTime<Utc>,
    slot_key: &str,
) -> Outcome {
    let zone = Zone::parse(&rule.timezone);
    let local = zone.local(now);
    if rule.watches_one() {
        let at = last_complete(&rule.grain, local);
        let period = key(&rule.grain, at);
        let fail = |e: String| Outcome {
            outcome: "error".into(),
            period: period.clone(),
            alert: None,
            error: Some(e),
        };
        let meta = match meta(m, &rule.metrics[0]) {
            Ok(x) => x,
            Err(e) => return fail(e),
        };
        let back = if rule.kind == "anomaly" {
            rule.baseline as i64
        } else {
            0
        };
        let shown = 30.max(back + 1);
        let from = step(&rule.grain, at, -(shown - 1).max(back));
        let pts = match series(m, &meta.id, &rule.grain, &rule.filters, from, at) {
            Ok(x) => x,
            Err(e) => return fail(e),
        };
        let map: HashMap<String, f64> = pts.iter().cloned().collect();
        let v = verdict(rule, &map, at);
        let (fire, basis, x) = match v {
            Verdict::Fire(b, x) => (true, b, x),
            Verdict::Calm(b, x) => (false, b, x),
            Verdict::NoData => {
                return Outcome {
                    outcome: "no_data".into(),
                    period,
                    alert: None,
                    error: None,
                };
            }
            Verdict::NotEnough => {
                return Outcome {
                    outcome: "not_enough".into(),
                    period,
                    alert: None,
                    error: None,
                };
            }
        };
        if !fire {
            return Outcome {
                outcome: "ok".into(),
                period,
                alert: None,
                error: None,
            };
        }
        let mut a = new_alert(rule, zone, period.clone(), now);
        let item = Item {
            metric: meta.id.clone(),
            name: meta.name.clone(),
            unit: meta.unit.clone(),
            good_direction: meta.good_direction.clone(),
            value: Some(x),
            prev: basis.mean,
            change_pct: basis.change_pct,
            t: period.clone(),
            target: meta.target,
            error: None,
        };
        a.text = w.watch_text(rule, &item, &basis);
        a.summary = vec![a.text.clone()];
        let keep = pts.len().saturating_sub(30);
        a.series = pts[keep..]
            .iter()
            .map(|(t, v)| Point {
                t: t.clone(),
                value: *v,
            })
            .collect();
        a.items = vec![item];
        a.basis = Some(basis);
        return Outcome {
            outcome: "alert".into(),
            period,
            alert: Some(a),
            error: None,
        };
    }
    // Scheduled and report: the last two buckets of every metric.
    let at = last_complete(&rule.grain, local);
    let items = report_items(rule, m, at);
    if items.iter().all(|i| i.error.is_some()) {
        let e = items
            .first()
            .and_then(|i| i.error.clone())
            .unwrap_or_else(|| "error.no_metric".into());
        return Outcome {
            outcome: "error".into(),
            period: slot_key.to_string(),
            alert: None,
            error: Some(e),
        };
    }
    let mut a = new_alert(rule, zone, slot_key.to_string(), now);
    let lines: Vec<String> = items.iter().map(|i| w.item_line(i, &rule.grain)).collect();
    a.summary = if rule.kind == "report" {
        sum.summarize(rule, &items, w.lang)
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| top_lines(&items, &lines))
    } else {
        lines
    };
    a.text = if rule.kind == "report" {
        a.summary.first().cloned().unwrap_or_default()
    } else {
        w.t("msg.metrics_n", &[("n", items.len().to_string())])
    };
    a.items = items;
    Outcome {
        outcome: "sent".into(),
        period: slot_key.to_string(),
        alert: Some(a),
        error: None,
    }
}

/// The three metric lines with the largest change, for a report without a model answer.
fn top_lines(items: &[Item], lines: &[String]) -> Vec<String> {
    let mut idx: Vec<usize> = (0..items.len()).collect();
    idx.sort_by(|&a, &b| {
        let ca = items[a].change_pct.map(f64::abs).unwrap_or(-1.0);
        let cb = items[b].change_pct.map(f64::abs).unwrap_or(-1.0);
        cb.partial_cmp(&ca).unwrap_or(std::cmp::Ordering::Equal)
    });
    idx.into_iter().take(3).map(|i| lines[i].clone()).collect()
}

pub fn report_items(rule: &Rule, m: &dyn Metrics, at: NaiveDateTime) -> Vec<Item> {
    rule.metrics
        .iter()
        .map(|id| {
            let meta = match meta(m, id) {
                Ok(x) => x,
                Err(e) => {
                    return Item {
                        metric: id.clone(),
                        name: id.clone(),
                        error: Some(e),
                        ..Default::default()
                    };
                }
            };
            let prev_at = step(&rule.grain, at, -1);
            let mut item = Item {
                metric: meta.id.clone(),
                name: meta.name,
                unit: meta.unit,
                good_direction: meta.good_direction,
                target: meta.target,
                t: key(&rule.grain, at),
                ..Default::default()
            };
            match series(m, &meta.id, &rule.grain, &[], prev_at, at) {
                Ok(pts) => {
                    let map: HashMap<String, f64> = pts.into_iter().collect();
                    item.value = map.get(&key(&rule.grain, at)).copied();
                    item.prev = map.get(&key(&rule.grain, prev_at)).copied();
                    item.change_pct = match (item.value, item.prev) {
                        (Some(v), Some(p)) if p != 0.0 => Some((v - p) / p.abs() * 100.0),
                        _ => None,
                    };
                }
                Err(e) => item.error = Some(e),
            }
            item
        })
        .collect()
}

/// What the rule would have done over the recent buckets, for the editor: the series, the line it is compared
/// with, the buckets that would have alerted and the message of the latest one.
pub fn preview(
    rule: &Rule,
    m: &dyn Metrics,
    w: &Writer,
    now: DateTime<Utc>,
) -> Result<Value, String> {
    let zone = Zone::parse(&rule.timezone);
    let local = zone.local(now);
    let at = last_complete(&rule.grain, local);
    if !rule.watches_one() {
        let items = report_items(rule, m, at);
        let lines: Vec<String> = items.iter().map(|i| w.item_line(i, &rule.grain)).collect();
        let summary = if rule.kind == "report" {
            top_lines(&items, &lines)
        } else {
            lines
        };
        return Ok(
            json!({ "items": items, "sample": { "title": rule.name, "lines": summary, "at": w.at_label(local) } }),
        );
    }
    let meta = meta(m, &rule.metrics[0])?;
    let shown: i64 = match rule.grain.as_str() {
        "hour" => 72,
        "week" => 12,
        _ => 30,
    };
    let back = if rule.kind == "anomaly" {
        rule.baseline as i64
    } else {
        0
    };
    let first = step(&rule.grain, at, -(shown - 1));
    let pts = series(
        m,
        &meta.id,
        &rule.grain,
        &rule.filters,
        step(&rule.grain, first, -back),
        at,
    )?;
    let map: HashMap<String, f64> = pts.iter().cloned().collect();
    let mut out_series = vec![];
    let mut bounds = vec![];
    let mut hits = vec![];
    let mut latest: Option<(Item, Basis, NaiveDateTime)> = None;
    let mut last_seen: Option<(Item, Basis, NaiveDateTime)> = None;
    for k in 0..shown {
        let b = step(&rule.grain, first, k);
        let t = key(&rule.grain, b);
        let Some(&x) = map.get(&t) else { continue };
        out_series.push(json!({ "t": t, "value": x }));
        let v = verdict(rule, &map, b);
        let basis = match &v {
            Verdict::Fire(bs, _) | Verdict::Calm(bs, _) => Some(bs.clone()),
            _ => None,
        };
        if let Some(bs) = &basis {
            bounds.push(bound(rule, &t, bs));
            let item = Item {
                name: meta.name.clone(),
                unit: meta.unit.clone(),
                value: Some(x),
                change_pct: bs.change_pct,
                prev: bs.mean,
                t: t.clone(),
                ..Default::default()
            };
            last_seen = Some((item, bs.clone(), b));
        }
        if let Verdict::Fire(bs, x) = v {
            hits.push(json!(t));
            let item = Item {
                name: meta.name.clone(),
                unit: meta.unit.clone(),
                value: Some(x),
                change_pct: bs.change_pct,
                prev: bs.mean,
                t: t.clone(),
                ..Default::default()
            };
            latest = Some((item, bs, b));
        }
    }
    let fired = latest.is_some();
    let sample = latest.or(last_seen).map(|(item, bs, b)| {
        json!({ "title": rule.name, "lines": [w.watch_text(rule, &item, &bs)], "at": w.at_label(step(&rule.grain, b, 1)), "t": item.t, "fired": fired })
    });
    Ok(json!({
        "metric": { "id": meta.id, "name": meta.name, "unit": meta.unit },
        "grain": rule.grain, "count": shown, "series": out_series, "bounds": bounds, "hits": hits, "sample": sample,
    }))
}

fn bound(rule: &Rule, t: &str, b: &Basis) -> Value {
    if rule.kind == "threshold" {
        return json!({ "t": t, "line": b.limit });
    }
    let mean = b.mean.unwrap_or(0.0);
    if rule.method == "percent" {
        return json!({ "t": t, "line": mean * (1.0 + rule.value / 100.0) });
    }
    let sd = b.sd.unwrap_or(0.0);
    let hi = (rule.direction != "down").then_some(mean + rule.value * sd);
    let lo = (rule.direction != "up").then_some(mean - rule.value * sd);
    json!({ "t": t, "hi": hi, "lo": lo })
}
