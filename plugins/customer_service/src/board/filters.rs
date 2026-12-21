//! Record conditions on the screen and how they become query filters. Groups are joined with OR, conditions inside
//! a group with AND. The data section takes one AND list, so OR groups are read one by one and merged by record key.
use crate::board::period::{condition_range, ymd};
use chrono::NaiveDate;
use serde_json::{Value, json};
use std::collections::HashSet;

pub const PLAIN_OPS: [&str; 11] = [
    "eq",
    "ne",
    "in",
    "not_in",
    "gt",
    "gte",
    "lt",
    "lte",
    "contains",
    "empty",
    "not_empty",
];
pub const DATE_OPS: [&str; 7] = [
    "today",
    "this_week",
    "last_week",
    "this_month",
    "last_month",
    "last_n_days",
    "between",
];
pub const AVG_OPS: [&str; 2] = ["avg_gt", "avg_lt"];

pub fn known_op(op: &str) -> bool {
    PLAIN_OPS.contains(&op) || DATE_OPS.contains(&op) || AVG_OPS.contains(&op)
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| match x {
                Value::String(s) => Some(s.clone()),
                Value::Null => None,
                other => Some(other.to_string()),
            })
            .collect(),
        Value::String(s) => vec![s.clone()],
        Value::Null => vec![],
        other => vec![other.to_string()],
    }
}

/// One group of conditions as query filters. `avg` gives the average of a numeric field over all records.
pub fn resolve_group(
    conds: &[Value],
    today: NaiveDate,
    avg: &dyn Fn(&str) -> Result<Option<f64>, String>,
) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for c in conds {
        let field = c["field"].as_str().unwrap_or_default();
        let op = c["op"].as_str().unwrap_or_default();
        if field.is_empty() || !known_op(op) {
            return Err("error.bad_filter".into());
        }
        let values = strings(&c["values"]);
        let n = c["n"].as_f64().unwrap_or(1.0);
        if DATE_OPS.contains(&op) {
            let r = condition_range(op, &values, n, today).ok_or("error.bad_filter")?;
            // A date alone sorts before the same date with a time, so days kept without a time still count.
            out.push(json!({ "field": field, "op": "gte", "values": [ymd(r.from)] }));
            out.push(json!({ "field": field, "op": "lte", "values": [format!("{} 23:59:59", ymd(r.to))] }));
        } else if AVG_OPS.contains(&op) {
            let a = avg(field)?.ok_or("error.no_average")?;
            let limit = a * if n > 0.0 { n } else { 1.0 };
            out.push(json!({ "field": field, "op": if op == "avg_gt" { "gt" } else { "lt" }, "values": [limit.to_string()] }));
        } else {
            if !matches!(op, "empty" | "not_empty") && values.is_empty() {
                return Err("error.bad_filter".into());
            }
            out.push(json!({ "field": field, "op": op, "values": values }));
        }
    }
    Ok(out)
}

fn key_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Rows of several OR groups without repeats (by `key`), in the given order.
pub fn merge(groups: Vec<Vec<Value>>, key: &str) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for rows in groups {
        for r in rows {
            if seen.insert(key_text(&r[key])) {
                out.push(r);
            }
        }
    }
    out
}

/// Sorts rows by a field: numbers as numbers, everything else as text, empty values last.
pub fn sort_rows(rows: &mut [Value], field: &str, desc: bool) {
    rows.sort_by(|a, b| {
        let (x, y) = (&a[field], &b[field]);
        let ord = match (x.is_null(), y.is_null()) {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => return std::cmp::Ordering::Greater,
            (false, true) => return std::cmp::Ordering::Less,
            _ => match (x.as_f64(), y.as_f64()) {
                (Some(p), Some(q)) => p.partial_cmp(&q).unwrap_or(std::cmp::Ordering::Equal),
                _ => key_text(x).cmp(&key_text(y)),
            },
        };
        if desc { ord.reverse() } else { ord }
    });
}

/// Counts by value of one field, largest first.
pub fn count_by(rows: &[Value], field: &str, day: bool) -> Vec<(String, i64)> {
    let mut m: std::collections::BTreeMap<String, i64> = Default::default();
    for r in rows {
        let v = &r[field];
        if v.is_null() {
            continue;
        }
        let mut k = key_text(v);
        if day {
            k = k.chars().take(10).collect();
        }
        *m.entry(k).or_default() += 1;
    }
    let mut out: Vec<(String, i64)> = m.into_iter().collect();
    if !day {
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    }
    out
}

/// Checks model output against the object's fields and the known operators. Bad conditions are dropped.
pub fn clean_groups(v: &Value, fields: &[(String, String)]) -> (Vec<Vec<Value>>, usize) {
    let mut dropped = 0;
    let mut out = Vec::new();
    for g in v.as_array().into_iter().flatten() {
        let mut group = Vec::new();
        for c in g["conditions"]
            .as_array()
            .or(g.as_array())
            .into_iter()
            .flatten()
        {
            let field = c["field"].as_str().unwrap_or_default();
            let field = fields
                .iter()
                .find(|(f, n)| f == field || n == field)
                .map(|f| f.0.clone());
            let op = c["op"].as_str().unwrap_or_default();
            let mut values = strings(&c["values"]);
            // The model may put the number of a comparison in `n`.
            if values.is_empty()
                && matches!(op, "eq" | "ne" | "gt" | "gte" | "lt" | "lte")
                && let Some(n) = c["n"].as_f64()
            {
                values.push(n.to_string());
            }
            let ok = field.is_some()
                && known_op(op)
                && (matches!(op, "empty" | "not_empty")
                    || DATE_OPS.contains(&op)
                    || AVG_OPS.contains(&op)
                    || !values.is_empty());
            if !ok {
                dropped += 1;
                continue;
            }
            let mut cond = json!({ "field": field, "op": op, "values": values });
            if let Some(n) = c["n"].as_f64().filter(|n| *n > 0.0) {
                cond["n"] = json!(n);
            }
            group.push(cond);
        }
        if !group.is_empty() {
            out.push(group);
        }
    }
    (out, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_and_average_conditions_become_filters() {
        let today = crate::board::period::parse("2026-12-21").unwrap();
        let conds = vec![
            json!({ "field": "접수 시각", "op": "this_week", "values": [] }),
            json!({ "field": "VOC", "op": "in", "values": ["환불 요청", "상품 불량"] }),
            json!({ "field": "첫 응답 분", "op": "avg_gt", "values": [], "n": 2 }),
        ];
        let f = resolve_group(&conds, today, &|field| {
            Ok(if field == "첫 응답 분" {
                Some(30.5)
            } else {
                None
            })
        })
        .unwrap();
        assert_eq!(
            f[0],
            json!({ "field": "접수 시각", "op": "gte", "values": ["2026-12-21"] })
        );
        assert_eq!(f[1]["op"], "lte");
        assert_eq!(f[2]["values"][1], "상품 불량");
        assert_eq!(
            f[3],
            json!({ "field": "첫 응답 분", "op": "gt", "values": ["61"] })
        );
        assert!(
            resolve_group(
                &[json!({ "field": "x", "op": "drop table" })],
                today,
                &|_| Ok(None)
            )
            .is_err()
        );
        assert!(
            resolve_group(
                &[json!({ "field": "x", "op": "eq", "values": [] })],
                today,
                &|_| Ok(None)
            )
            .is_err()
        );
        assert_eq!(
            resolve_group(&[json!({ "field": "x", "op": "avg_lt" })], today, &|_| Ok(
                None
            ))
            .unwrap_err(),
            "error.no_average"
        );
    }

    #[test]
    fn or_groups_merge_by_key_and_sort() {
        let a = vec![
            json!({ "id": "Q1", "m": 5 }),
            json!({ "id": "Q2", "m": null }),
        ];
        let b = vec![
            json!({ "id": "Q2", "m": null }),
            json!({ "id": "Q3", "m": 40 }),
        ];
        let mut rows = merge(vec![a, b], "id");
        assert_eq!(rows.len(), 3);
        sort_rows(&mut rows, "m", true);
        assert_eq!(
            rows.iter()
                .map(|r| r["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["Q3", "Q1", "Q2"]
        );
        let c = count_by(
            &[
                json!({ "t": "2026-12-20 10:00:00" }),
                json!({ "t": "2026-12-20 11:00:00" }),
                json!({ "t": "2026-12-19 09:00:00" }),
            ],
            "t",
            true,
        );
        assert_eq!(
            c,
            vec![("2026-12-19".to_string(), 1), ("2026-12-20".to_string(), 2)]
        );
    }

    #[test]
    fn model_filters_are_checked() {
        let fields = vec![
            ("채널".to_string(), "채널".to_string()),
            ("ai:abc".to_string(), "VOC 분류".to_string()),
            ("별점".to_string(), "별점".to_string()),
        ];
        let v = json!([
            { "conditions": [
                { "field": "VOC 분류", "op": "eq", "values": ["배송 지연"] },
                { "field": "별점", "op": "lte", "values": ["2"] },
                { "field": "없는 열", "op": "eq", "values": ["x"] },
                { "field": "채널", "op": "sql", "values": ["1=1"] }
            ] },
            { "conditions": [] }
        ]);
        let (groups, dropped) = clean_groups(&v, &fields);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0][0]["field"], "ai:abc");
        assert_eq!(dropped, 2);
    }

    #[test]
    fn a_comparison_number_in_n_is_kept() {
        let fields = vec![("만족도".to_string(), "만족도".to_string())];
        let (groups, dropped) = clean_groups(
            &json!([{ "conditions": [{ "field": "만족도", "op": "lte", "values": [], "n": 2 }] }]),
            &fields,
        );
        assert_eq!((groups[0][0]["values"].clone(), dropped), (json!(["2"]), 0));
    }
}
