use crate::alert::engine::*;
use crate::alert::model::*;
use crate::alert::store::{AlertQuery, Store};
use crate::text::Texts;
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

fn local(s: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
}

fn texts() -> Texts {
    Texts::load(Path::new(env!("CARGO_MANIFEST_DIR")), "alert")
}

fn rule(kind: &str) -> Rule {
    Rule {
        id: "r1".into(),
        name: "매출 급감".into(),
        kind: kind.into(),
        metrics: vec!["m1".into()],
        ..Default::default()
    }
}

/// Data section stand-in: daily values per metric, ignoring filters except one that halves values.
struct Fake {
    days: HashMap<String, Vec<(String, f64)>>,
    asked: RefCell<Vec<Value>>,
}

impl Fake {
    fn new() -> Self {
        Fake {
            days: HashMap::new(),
            asked: RefCell::new(vec![]),
        }
    }
    fn series(mut self, metric: &str, start: &str, values: &[f64]) -> Self {
        let d0 = NaiveDate::parse_from_str(start, "%Y-%m-%d").unwrap();
        let pts = values
            .iter()
            .enumerate()
            .map(|(i, v)| ((d0 + chrono::Duration::days(i as i64)).to_string(), *v))
            .collect();
        self.days.insert(metric.into(), pts);
        self
    }
}

impl Metrics for Fake {
    fn query(&self, args: Value) -> Result<Value, String> {
        self.asked.borrow_mut().push(args.clone());
        let m = args["metric"].as_str().unwrap();
        let pts = self.days.get(m).ok_or("data.error.no_metric")?;
        let (from, to) = (args["from"].as_str().unwrap(), args["to"].as_str().unwrap());
        let series: Vec<Value> = pts
            .iter()
            .filter(|(t, _)| t.as_str() >= from && t.as_str() <= to)
            .map(|(t, v)| json!({ "t": t, "value": v }))
            .collect();
        Ok(json!({ "series": series }))
    }
    fn metric(&self, id: &str) -> Result<Value, String> {
        if !self.days.contains_key(id) {
            return Err("data.error.no_metric".into());
        }
        let name = if id == "m1" { "매출" } else { "문의 수" };
        let unit = if id == "m1" { "원" } else { "건" };
        Ok(json!({ "id": id, "name": name, "unit": unit, "good_direction": "up" }))
    }
}

fn points(values: &[(&str, f64)]) -> HashMap<String, f64> {
    values.iter().map(|(t, v)| (t.to_string(), *v)).collect()
}

#[test]
fn slots_follow_the_schedule() {
    let mut r = rule("anomaly");
    r.check = "hourly".into();
    r.window_from = "09:00".into();
    r.window_to = "22:00".into();
    assert_eq!(slot(&r, local("2026-12-21 08:59")), None);
    assert_eq!(
        slot(&r, local("2026-12-21 09:00")).as_deref(),
        Some("2026-12-21T09")
    );
    assert_eq!(
        slot(&r, local("2026-12-21 22:40")).as_deref(),
        Some("2026-12-21T22")
    );
    assert_eq!(slot(&r, local("2026-12-21 23:00")), None);
    r.check = "daily".into();
    r.time = "09:30".into();
    assert_eq!(slot(&r, local("2026-12-21 09:29")), None);
    assert_eq!(
        slot(&r, local("2026-12-21 09:30")).as_deref(),
        Some("2026-12-21")
    );
    r.check = "weekdays".into();
    // 2026-12-19 is a Saturday.
    assert_eq!(slot(&r, local("2026-12-19 10:00")), None);
    assert_eq!(
        slot(&r, local("2026-12-18 10:00")).as_deref(),
        Some("2026-12-18")
    );
    r.check = "weekly".into();
    r.weekday = 1;
    assert_eq!(
        slot(&r, local("2026-12-21 10:00")).as_deref(),
        Some("2026-12-21")
    );
    assert_eq!(slot(&r, local("2026-12-22 10:00")), None);
    // A window that crosses midnight.
    r.check = "hourly".into();
    r.window_from = "22:00".into();
    r.window_to = "02:00".into();
    assert!(slot(&r, local("2026-12-21 23:10")).is_some());
    assert!(slot(&r, local("2026-12-21 01:10")).is_some());
    assert!(slot(&r, local("2026-12-21 12:10")).is_none());
}

#[test]
fn time_zones_move_the_local_clock() {
    let utc: DateTime<Utc> = Utc.with_ymd_and_hms(2026, 12, 21, 1, 0, 0).unwrap();
    let seoul = Zone::parse("Asia/Seoul");
    assert_eq!(seoul.local(utc), local("2026-12-21 10:00"));
    assert_eq!(seoul.offset_minutes(utc), 540);
    assert_eq!(
        Zone::parse("America/New_York").local(utc),
        local("2026-12-20 20:00")
    );
    assert_eq!(utc_label(540), "UTC+9");
    assert_eq!(utc_label(-210), "UTC-3:30");
    assert_eq!(utc_label(0), "UTC");
    // The same UTC moment is a different daily slot in each zone.
    let mut r = rule("scheduled");
    r.check = "daily".into();
    r.time = "09:00".into();
    assert_eq!(slot(&r, seoul.local(utc)).as_deref(), Some("2026-12-21"));
    assert_eq!(
        slot(&r, Zone::parse("America/New_York").local(utc)),
        Some("2026-12-20".into())
    );
}

#[test]
fn buckets_match_query_keys() {
    let at = local("2026-12-23 10:15");
    assert_eq!(key("hour", last_complete("hour", at)), "2026-12-23T09:00");
    assert_eq!(key("day", last_complete("day", at)), "2026-12-22");
    // Weeks start on Monday: the week before the week of Wed 12/23 starts Mon 12/14.
    assert_eq!(key("week", last_complete("week", at)), "2026-12-14");
    assert_eq!(
        key("day", step("day", local("2027-01-01 00:00"), -1)),
        "2026-12-31"
    );
}

#[test]
fn anomaly_by_standard_deviation() {
    let mut r = rule("anomaly");
    r.baseline = 5;
    r.method = "stddev".into();
    r.value = 3.0;
    let at = local("2026-12-06 00:00");
    let base = [
        ("2026-12-01", 100.0),
        ("2026-12-02", 102.0),
        ("2026-12-03", 98.0),
        ("2026-12-04", 101.0),
        ("2026-12-05", 99.0),
    ];
    let mut p = points(&base);
    p.insert("2026-12-06".into(), 130.0);
    let Verdict::Fire(b, x) = anomaly(&r, &p, at) else {
        panic!("should fire")
    };
    assert_eq!(x, 130.0);
    assert_eq!(b.n, 5);
    assert!((b.mean.unwrap() - 100.0).abs() < 1e-9);
    assert!(b.z.unwrap() > 3.0);
    p.insert("2026-12-06".into(), 103.0);
    assert!(matches!(anomaly(&r, &p, at), Verdict::Calm(..)));
    // A drop is ignored when only rises count.
    r.direction = "up".into();
    p.insert("2026-12-06".into(), 70.0);
    assert!(matches!(anomaly(&r, &p, at), Verdict::Calm(..)));
    r.direction = "down".into();
    assert!(matches!(anomaly(&r, &p, at), Verdict::Fire(..)));
}

#[test]
fn anomaly_by_percent_and_missing_data() {
    let mut r = rule("anomaly");
    r.baseline = 4;
    r.method = "percent".into();
    r.value = -10.0;
    let at = local("2026-12-05 00:00");
    let mut p = points(&[
        ("2026-12-01", 200.0),
        ("2026-12-02", 200.0),
        ("2026-12-03", 200.0),
        ("2026-12-04", 200.0),
        ("2026-12-05", 175.0),
    ]);
    let Verdict::Fire(b, _) = anomaly(&r, &p, at) else {
        panic!("should fire")
    };
    assert!((b.change_pct.unwrap() + 12.5).abs() < 1e-9);
    p.insert("2026-12-05".into(), 185.0);
    assert!(matches!(anomaly(&r, &p, at), Verdict::Calm(..)));
    r.value = 10.0;
    p.insert("2026-12-05".into(), 225.0);
    assert!(matches!(anomaly(&r, &p, at), Verdict::Fire(..)));
    // No value for the bucket, or too few earlier buckets.
    assert_eq!(anomaly(&r, &p, local("2026-12-06 00:00")), Verdict::NoData);
    let few = points(&[("2026-12-04", 200.0), ("2026-12-05", 100.0)]);
    assert_eq!(anomaly(&r, &few, at), Verdict::NotEnough);
    // A flat history with a change still alerts.
    let mut s = rule("anomaly");
    s.baseline = 3;
    s.method = "stddev".into();
    s.value = 3.0;
    let flat = points(&[
        ("2026-12-02", 5.0),
        ("2026-12-03", 5.0),
        ("2026-12-04", 5.0),
        ("2026-12-05", 9.0),
    ]);
    assert!(matches!(anomaly(&s, &flat, at), Verdict::Fire(..)));
}

#[test]
fn threshold_above_and_below() {
    let mut r = rule("threshold");
    r.value = 3.0;
    let at = local("2026-12-05 00:00");
    let p = points(&[("2026-12-05", 3.4)]);
    assert!(matches!(threshold(&r, &p, at), Verdict::Fire(..)));
    r.op = "lt".into();
    assert!(matches!(threshold(&r, &p, at), Verdict::Calm(..)));
    r.value = 95.0;
    assert!(matches!(threshold(&r, &p, at), Verdict::Fire(..)));
    assert_eq!(
        threshold(&r, &p, local("2026-12-06 00:00")),
        Verdict::NoData
    );
}

#[test]
fn evaluate_anomaly_writes_the_message() {
    let tx = texts();
    let w = Writer {
        texts: &tx,
        lang: "ko",
    };
    let mut vals = vec![20_000_000.0; 20];
    vals.push(18_120_000.0);
    let fake = Fake::new().series("m1", "2026-12-01", &vals);
    let mut r = rule("anomaly");
    r.method = "percent".into();
    r.value = -5.0;
    r.timezone = "Asia/Seoul".into();
    r.filters = vec![Filter {
        field: "채널".into(),
        op: "eq".into(),
        values: vec!["스마트스토어".into()],
    }];
    // 12/22 10:00 in Seoul: the last day that has ended is 12/21.
    let now = Utc.with_ymd_and_hms(2026, 12, 22, 1, 0, 0).unwrap();
    let out = evaluate(&r, &fake, &w, &NoSummary, now, "2026-12-22T10");
    assert_eq!(out.outcome, "alert");
    assert_eq!(out.period, "2026-12-21");
    let a = out.alert.unwrap();
    assert_eq!(
        a.text,
        "스마트스토어 매출 18,120,000원, 직전 14일 평균 대비 -9.4%"
    );
    assert_eq!(a.items[0].value, Some(18_120_000.0));
    assert_eq!(a.series.last().unwrap().t, "2026-12-21");
    assert_eq!(a.timezone, "Asia/Seoul");
    // The filters and range reach the data section.
    let asked = fake.asked.borrow();
    assert_eq!(asked[0]["filters"][0]["values"][0], "스마트스토어");
    assert_eq!(asked[0]["to"], "2026-12-21");
    assert_eq!(asked[0]["grain"], "day");
    drop(asked);
    // English uses the other word order.
    let en = Writer {
        texts: &tx,
        lang: "en",
    };
    let out = evaluate(&r, &fake, &en, &NoSummary, now, "x");
    assert_eq!(
        out.alert.unwrap().text,
        "매출 (스마트스토어) 18,120,000 원, -9.4% against the average of the last 14 days"
    );
}

#[test]
fn evaluate_reports_errors_and_calm_days() {
    let tx = texts();
    let w = Writer {
        texts: &tx,
        lang: "ko",
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 22, 1, 0, 0).unwrap();
    let fake = Fake::new().series("m1", "2026-12-01", &[100.0; 21]);
    let mut r = rule("anomaly");
    r.timezone = "Asia/Seoul".into();
    assert_eq!(evaluate(&r, &fake, &w, &NoSummary, now, "s").outcome, "ok");
    r.metrics = vec!["nope".into()];
    let out = evaluate(&r, &fake, &w, &NoSummary, now, "s");
    assert_eq!(out.outcome, "error");
    assert_eq!(out.error.as_deref(), Some("data.error.no_metric"));
    // Threshold on a day with no value.
    let mut t = rule("threshold");
    t.timezone = "Asia/Seoul".into();
    let late = Utc.with_ymd_and_hms(2026, 12, 30, 1, 0, 0).unwrap();
    assert_eq!(
        evaluate(&t, &fake, &w, &NoSummary, late, "s").outcome,
        "no_data"
    );
}

struct Lines;
impl Summarizer for Lines {
    fn summarize(&self, _: &Rule, items: &[Item], _: &str) -> Option<Vec<String>> {
        Some(vec![format!("{}개 지표 요약", items.len())])
    }
}

#[test]
fn scheduled_and_report_rules_list_every_metric() {
    let tx = texts();
    let w = Writer {
        texts: &tx,
        lang: "ko",
    };
    let now = Utc.with_ymd_and_hms(2026, 12, 22, 0, 0, 0).unwrap();
    let fake = Fake::new()
        .series("m1", "2026-12-19", &[100.0, 200.0, 210.0])
        .series("m2", "2026-12-19", &[10.0, 40.0, 30.0]);
    let mut r = rule("scheduled");
    r.metrics = vec!["m1".into(), "m2".into()];
    r.check = "daily".into();
    r.timezone = "Asia/Seoul".into();
    let out = evaluate(&r, &fake, &w, &NoSummary, now, "2026-12-22");
    assert_eq!(out.outcome, "sent");
    let a = out.alert.unwrap();
    assert_eq!(a.period, "2026-12-22");
    assert_eq!(
        a.summary,
        vec![
            "매출 210원, 전날 대비 +5%".to_string(),
            "문의 수 30건, 전날 대비 -25%".to_string()
        ]
    );
    assert_eq!(a.text, "지표 2개");
    // A report without a model answer keeps the largest changes first.
    r.kind = "report".into();
    let a = evaluate(&r, &fake, &w, &NoSummary, now, "s").alert.unwrap();
    assert_eq!(a.summary[0], "문의 수 30건, 전날 대비 -25%");
    let a = evaluate(&r, &fake, &w, &Lines, now, "s").alert.unwrap();
    assert_eq!(a.summary, vec!["2개 지표 요약".to_string()]);
    assert_eq!(a.text, "2개 지표 요약");
}

#[test]
fn preview_counts_past_alerts() {
    let tx = texts();
    let w = Writer {
        texts: &tx,
        lang: "ko",
    };
    let mut vals: Vec<f64> = (0..50).map(|i| 100.0 + (i % 3) as f64).collect();
    vals[40] = 60.0;
    vals[49] = 55.0;
    let fake = Fake::new().series("m1", "2026-11-03", &vals);
    let mut r = rule("anomaly");
    r.method = "percent".into();
    r.value = -20.0;
    r.timezone = "Asia/Seoul".into();
    let now = Utc.with_ymd_and_hms(2026, 12, 23, 3, 0, 0).unwrap();
    let p = preview(&r, &fake, &w, now).unwrap();
    assert_eq!(p["count"], 30);
    assert_eq!(p["series"].as_array().unwrap().len(), 30);
    let hits: Vec<&str> = p["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(hits, vec!["2026-12-13", "2026-12-22"]);
    assert_eq!(p["sample"]["fired"], true);
    assert!(p["bounds"][0]["line"].as_f64().unwrap() > 70.0);
}

#[test]
fn weekly_reports_ask_for_whole_weeks() {
    let tx = texts();
    let w = Writer {
        texts: &tx,
        lang: "ko",
    };
    let fake = Fake::new().series("m1", "2026-12-07", &[1.0; 14]);
    let mut r = rule("report");
    r.grain = "week".into();
    r.check = "weekly".into();
    r.timezone = "Asia/Seoul".into();
    // Monday 12/21 09:00 in Seoul: the last week that has ended is 12/14..12/20.
    let now = Utc.with_ymd_and_hms(2026, 12, 21, 0, 0, 0).unwrap();
    evaluate(&r, &fake, &w, &NoSummary, now, "s");
    let asked = fake.asked.borrow();
    assert_eq!(asked[0]["from"], "2026-12-07");
    assert_eq!(asked[0]["to"], "2026-12-20");
    assert_eq!(asked[0]["grain"], "week");
}

#[test]
fn rules_are_checked() {
    let mut r = rule("anomaly");
    r.name = "  ".into();
    assert_eq!(r.validate(), Err("error.need_name".into()));
    let mut r = rule("anomaly");
    r.metrics = vec!["a".into(), "b".into()];
    r.method = "percent".into();
    r.value = -10.0;
    r.validate().unwrap();
    assert_eq!(r.metrics, vec!["a".to_string()]);
    let mut r = rule("scheduled");
    r.check = "hourly".into();
    assert_eq!(r.validate(), Err("error.bad_check".into()));
    let mut r = rule("anomaly");
    r.timezone = "Mars/Base".into();
    assert_eq!(r.validate(), Err("error.bad_timezone".into()));
    let mut r = rule("anomaly");
    r.baseline = 1;
    assert_eq!(r.validate(), Err("error.bad_baseline".into()));
    let mut r = rule("threshold");
    r.op = "eq".into();
    assert_eq!(r.validate(), Err("error.bad_op".into()));
    let mut r = rule("report");
    r.grain = "hour".into();
    r.check = "weekly".into();
    assert_eq!(r.validate(), Err("error.bad_grain".into()));
}

#[test]
fn one_alert_per_rule_and_period() {
    let dir = std::env::temp_dir().join(format!(
        "customer_service_alert_test_{}",
        crate::util::new_id()
    ));
    let store = Store::new(&dir.join("customer_service.sqlite"));
    let a = Alert {
        id: "a1".into(),
        rule: "r1".into(),
        period: "2026-12-21".into(),
        at: "2026-12-22T01:00:00Z".into(),
        status: "new".into(),
        ..Default::default()
    };
    assert!(store.add_alert(&a).unwrap());
    let again = Alert {
        id: "a2".into(),
        ..a.clone()
    };
    assert!(!store.add_alert(&again).unwrap());
    let other = Alert {
        id: "a3".into(),
        period: "2026-12-22".into(),
        at: "2026-12-23T01:00:00Z".into(),
        ..a.clone()
    };
    assert!(store.add_alert(&other).unwrap());
    assert_eq!(store.count(Some("new")), 2);
    assert_eq!(store.alert_for("r1", "2026-12-21").unwrap().id, "a1");
    let mut x = store.alert("a1").unwrap();
    x.status = "acked".into();
    store.put_alert(&x).unwrap();
    assert_eq!(
        store
            .alerts(&AlertQuery {
                status: Some("new"),
                ..Default::default()
            })
            .len(),
        1
    );
    assert_eq!(
        store.alerts(&AlertQuery {
            since: Some("2026-12-23T00:00:00Z"),
            ..Default::default()
        })[0]
            .id,
        "a3"
    );
    assert_eq!(
        store.last_alert_at("r1").as_deref(),
        Some("2026-12-23T01:00:00Z")
    );
    let mut r = rule("anomaly");
    r.id = "r9".into();
    store.put_rule(&r).unwrap();
    r.name = "바뀐 이름".into();
    store.put_rule(&r).unwrap();
    assert_eq!(store.rules().len(), 1);
    assert_eq!(store.rule("r9").unwrap().name, "바뀐 이름");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn locales_have_every_message_the_process_writes() {
    let tx = texts();
    for lang in crate::LANGS {
        for key in [
            "notice.alert",
            "msg.filtered",
            "msg.base_hour",
            "msg.base_day",
            "msg.base_week",
            "msg.anomaly",
            "msg.anomaly_z",
            "msg.anomaly_mean",
            "msg.threshold_gt",
            "msg.threshold_lt",
            "msg.item",
            "msg.item_day",
            "msg.item_week",
            "msg.item_none",
            "msg.metrics_n",
            "msg.at",
            "msg.task_title",
            "msg.test",
        ] {
            assert_ne!(tx.t(lang, key, &[]), key, "{lang} {key}");
        }
    }
}

#[test]
fn webhook_addresses() {
    assert!(crate::alert::app::valid_webhook(
        "https://hooks.slack.com/services/T000/B000/XXXX"
    ));
    assert!(!crate::alert::app::valid_webhook(
        "http://hooks.slack.com/services/T000"
    ));
    assert!(!crate::alert::app::valid_webhook(
        "https://example.com/hooks.slack.com/"
    ));
}

#[test]
fn a_task_is_captured_with_title_and_body() {
    assert_eq!(
        crate::util::capture_args("환불 급증\n환불 문의 21건\n근거: 표"),
        json!({ "title": "환불 급증", "body": "환불 문의 21건\n근거: 표" })
    );
    assert_eq!(
        crate::util::capture_args("환불 급증"),
        json!({ "title": "환불 급증" })
    );
}
