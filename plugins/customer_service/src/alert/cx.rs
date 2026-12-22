//! Alert kinds that watch conversations (angry customers right away, keyword spikes, a metric limit together with a
//! keyword spike) and the CX parts of reports. Conversation facts come through `Facts` (the CX section in the app).
use crate::alert::engine::{
    self, Metrics, Outcome, Summarizer, Writer, Zone, key, last_complete, step,
};
use crate::alert::model::*;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde_json::{Value, json};

pub trait Facts {
    /// `alert_facts` of the CX section.
    fn facts(&self, args: Value) -> Result<Value, String>;
    /// `report_lines` of the CX section.
    fn report(&self, args: Value) -> Result<Value, String>;
}

fn outcome(kind: &str, period: String, alert: Option<Alert>, error: Option<String>) -> Outcome {
    Outcome {
        outcome: kind.into(),
        period,
        alert,
        error,
    }
}

fn base_alert(rule: &Rule, zone: Zone, period: String, now: DateTime<Utc>) -> Alert {
    Alert {
        rule: rule.id.clone(),
        rule_name: rule.name.clone(),
        kind: rule.kind.clone(),
        at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        period,
        status: "new".into(),
        grain: rule.grain.clone(),
        title: rule.name.clone(),
        timezone: zone.name(),
        ..Default::default()
    }
}

/// The keyword rows that are spikes for this rule over the last complete bucket against the one before.
fn spikes(rule: &Rule, f: &dyn Facts, at: chrono::NaiveDateTime) -> Result<Vec<Value>, String> {
    let to = step(&rule.grain, at, 1) - chrono::Duration::days(1);
    let prev = step(&rule.grain, at, -1);
    let v = f.facts(json!({
        "kind": "keywords", "from": key("day", at), "to": key("day", to),
        "prev_from": key("day", prev), "prev_to": key("day", at - chrono::Duration::days(1)),
        "spike_pct": rule.kw_pct, "spike_min": rule.kw_min, "keyword": rule.keyword,
    }))?;
    Ok(v["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r["spike"] == true)
        .collect())
}

fn spike_line(w: &Writer, r: &Value) -> String {
    w.t(
        "msg.keyword_spike",
        &[
            (
                "keyword",
                r["keyword"].as_str().unwrap_or_default().to_string(),
            ),
            ("n", r["cur"].as_i64().unwrap_or(0).to_string()),
            (
                "change",
                r["delta"]
                    .as_f64()
                    .map(crate::util::signed_pct)
                    .unwrap_or_else(|| w.t("msg.new", &[])),
            ),
        ],
    )
}

pub fn evaluate(
    rule: &Rule,
    f: &dyn Facts,
    m: &dyn Metrics,
    w: &Writer,
    sum: &dyn Summarizer,
    now: DateTime<Utc>,
    slot_key: &str,
) -> Outcome {
    let zone = Zone::parse(&rule.timezone);
    let local = zone.local(now);
    match rule.kind.as_str() {
        "angry" => {
            let since = rule
                .last_run
                .as_ref()
                .map(|r| r.at.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| rule.created_at.clone());
            let v = match f.facts(json!({ "kind": "angry", "since": since })) {
                Ok(v) => v,
                Err(e) => return outcome("error", slot_key.into(), None, Some(e)),
            };
            let list = v["tickets"].as_array().cloned().unwrap_or_default();
            let Some(last) = list.last() else {
                return outcome("ok", slot_key.into(), None, None);
            };
            let period = format!("angry:{}", last["id"].as_str().unwrap_or_default());
            let mut a = base_alert(rule, zone, period.clone(), now);
            a.summary = list
                .iter()
                .take(5)
                .map(|t| {
                    w.t(
                        "msg.angry_line",
                        &[
                            (
                                "channel",
                                w.t(
                                    &format!(
                                        "channel.{}",
                                        t["channel"].as_str().unwrap_or("other")
                                    ),
                                    &[],
                                ),
                            ),
                            (
                                "summary",
                                t["summary"].as_str().unwrap_or_default().to_string(),
                            ),
                        ],
                    )
                })
                .collect();
            a.text = w.t("msg.angry_n", &[("n", list.len().to_string())]);
            outcome("alert", period, Some(a), None)
        }
        "keyword_spike" => {
            let at = last_complete(&rule.grain, local);
            let period = key(&rule.grain, at);
            let rows = match spikes(rule, f, at) {
                Ok(r) => r,
                Err(e) => return outcome("error", period, None, Some(e)),
            };
            if rows.is_empty() {
                return outcome("ok", period, None, None);
            }
            let mut a = base_alert(rule, zone, period.clone(), now);
            a.summary = rows.iter().take(5).map(|r| spike_line(w, r)).collect();
            a.text = a.summary[0].clone();
            outcome("alert", period, Some(a), None)
        }
        "combo" => {
            // The metric part is a threshold rule on the same bucket; both parts must hold.
            let mut t = rule.clone();
            t.kind = "threshold".into();
            if t.grain == "month" {
                t.grain = "day".into();
            }
            let metric = engine::evaluate(&t, m, w, sum, now, slot_key);
            let at = last_complete(&t.grain, local);
            let period = metric.period.clone();
            let Some(mut a) = metric.alert else {
                return outcome(&metric.outcome, period, None, metric.error);
            };
            let rows = match spikes(&t, f, at) {
                Ok(r) => r,
                Err(e) => return outcome("error", period, None, Some(e)),
            };
            if rows.is_empty() {
                return outcome("ok", period, None, None);
            }
            a.kind = "combo".into();
            a.summary = vec![a.text.clone()];
            a.summary
                .extend(rows.iter().take(3).map(|r| spike_line(w, r)));
            a.text = a.summary.join(" / ");
            outcome("alert", period, Some(a), None)
        }
        _ => outcome(
            "error",
            slot_key.into(),
            None,
            Some("error.bad_kind".into()),
        ),
    }
}

/// The period a report covers: the last complete week, month or quarter (or day for daily reports).
pub fn report_range(rule: &Rule, local: chrono::NaiveDateTime) -> (NaiveDate, NaiveDate, bool) {
    let d = local.date();
    match rule.check.as_str() {
        "monthly" | "quarterly" => {
            let months = if rule.check == "quarterly" { 3 } else { 1 };
            let first = d.with_day(1).expect("day 1");
            let start_of_q = if months == 3 {
                crate::board::period::shift_months(first, -((first.month0() % 3) as i32))
            } else {
                first
            };
            let from = crate::board::period::shift_months(start_of_q, -months);
            (from, start_of_q - chrono::Duration::days(1), true)
        }
        _ => {
            let at = last_complete(&rule.grain, local).date();
            let to = step(&rule.grain, at.and_hms_opt(0, 0, 0).expect("valid"), 1).date()
                - chrono::Duration::days(1);
            (at, to, false)
        }
    }
}

/// CX lines for a report rule, added after its metric lines.
pub fn report_lines(
    rule: &Rule,
    f: &dyn Facts,
    lang: &str,
    local: chrono::NaiveDateTime,
) -> Vec<String> {
    if rule.include.is_empty() {
        return vec![];
    }
    let (from, to, monthly) = report_range(rule, local);
    f.report(json!({ "from": from.to_string(), "to": to.to_string(), "monthly": monthly, "include": rule.include, "lang": lang }))
        .ok()
        .and_then(|v| v["lines"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|l| l.as_str().map(String::from))
        .collect()
}
