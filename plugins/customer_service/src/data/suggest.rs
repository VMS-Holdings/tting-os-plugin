//! 'AI metric suggestions': the model sees object structure and the first 20 rows and proposes 3 to 8 metric
//! definitions. The plugin checks every field against the object and builds the SQL itself.
use crate::data::engine::{Engine, combine};
use crate::data::model::{
    AGGS, DERIVED_OPS, Derived, FILTER_OPS, Filter, Metric, Object, PERCENTILES, Sla,
};
use crate::data::query::{self, AggSpec};
use crate::util::clip;
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn system_prompt(lang: &str) -> String {
    format!(
        "You propose business metrics for the tables below. Write names and descriptions in {}.\n\
Return 3 to 8 candidates that a team would watch every day. Use only fields listed for an object (field ids exactly as given).\n\
- calc \"aggregate\": agg is one of count, sum, avg, count_distinct, percentile, sla. sum, avg and percentile need a number field. \
percentile is 50, 90, 95 or 99. sla needs two date fields (sla_start, sla_end) and sla_minutes.\n\
- calc \"derived\": a and b are names of other candidates or existing metrics, derived_op is ratio, diff or sum, scale is 100 for a percentage.\n\
- filters narrow the rows: op is eq, ne, in, not_in, gt, gte, lt, lte, contains; values are strings.\n\
- by: up to three category fields that are useful to split the metric.\n\
- good_direction: up when a higher value is better, down otherwise. unit: a short unit people write after the number.\n\
Do not repeat existing metrics. Leave unused text fields empty and unused numbers 0.",
        crate::data::ai::language_name(lang)
    )
}

pub fn schema() -> Value {
    let s = json!({ "type": "string" });
    let n = json!({ "type": "number" });
    json!({
        "type": "object",
        "properties": {
            "candidates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": s, "description": s, "object": s,
                        "calc": { "type": "string", "enum": ["aggregate", "derived"] },
                        "agg": { "type": "string", "enum": ["", "count", "sum", "avg", "count_distinct", "percentile", "sla"] },
                        "percentile": n, "field": s,
                        "filters": { "type": "array", "items": { "type": "object", "properties": {
                            "field": s, "op": { "type": "string", "enum": FILTER_OPS }, "values": { "type": "array", "items": s }
                        }, "required": ["field", "op", "values"], "additionalProperties": false } },
                        "by": { "type": "array", "items": s },
                        "unit": s, "good_direction": { "type": "string", "enum": ["up", "down"] },
                        "derived_op": { "type": "string", "enum": ["", "ratio", "diff", "sum"] }, "a": s, "b": s, "scale": n,
                        "sla_start": s, "sla_end": s, "sla_minutes": n
                    },
                    "required": ["name", "description", "object", "calc", "agg", "percentile", "field", "filters", "by", "unit", "good_direction", "derived_op", "a", "b", "scale", "sla_start", "sla_end", "sla_minutes"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["candidates"],
        "additionalProperties": false
    })
}

/// What the model reads: each object with its fields and first rows, and the metrics that already exist.
pub fn input(engine: &Engine, objects: &[Object], existing: &[Metric]) -> Value {
    let objs: Vec<Value> = objects
        .iter()
        .filter_map(|o| {
            let (t, _) = engine.target(o).ok()?;
            let fields: Vec<Value> = t
                .fields
                .iter()
                .map(|(f, k)| json!({ "field": f, "name": o.property(f).map(|p| p.name.clone()).unwrap_or(f.clone()), "kind": k }))
                .chain(t.ai.iter().map(|(id, k)| {
                    let name = engine.store.ai_property(id).map(|p| p.name).unwrap_or_default();
                    json!({ "field": format!("ai:{id}"), "name": name, "kind": k })
                }))
                .collect();
            let rows = engine
                .records(o, &json!({ "limit": 20 }))
                .ok()
                .map(|r| r["rows"].clone())
                .unwrap_or(json!([]));
            let rows: Vec<Value> = rows
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|r| {
                    let m: serde_json::Map<String, Value> = r
                        .as_object()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(k, v)| (k, v.as_str().map(|s| json!(clip(s, 120))).unwrap_or(v)))
                        .collect();
                    Value::Object(m)
                })
                .collect();
            Some(json!({ "object": o.id, "name": o.name, "key": o.key, "time": o.time, "fields": fields, "rows": rows }))
        })
        .collect();
    json!({
        "objects": objs,
        "existing_metrics": existing.iter().map(|m| json!({ "name": m.name, "kind": m.kind_label() })).collect::<Vec<_>>()
    })
}

/// A candidate as a metric definition, or `None` when it does not fit the objects.
pub fn to_metric(engine: &Engine, c: &Value, objects: &[Object]) -> Option<Metric> {
    let s = |k: &str| c[k].as_str().unwrap_or_default().trim().to_string();
    let name = clip(&s("name"), 80);
    if name.is_empty() {
        return None;
    }
    let mut m = Metric {
        id: String::new(),
        name,
        description: clip(&s("description"), 300),
        calc: s("calc"),
        unit: clip(&s("unit"), 16),
        good_direction: if s("good_direction") == "down" {
            "down".into()
        } else {
            "up".into()
        },
        grain: "day".into(),
        ..Default::default()
    };
    if m.calc == "derived" {
        let op = s("derived_op");
        if !DERIVED_OPS.contains(&op.as_str()) || s("a").is_empty() || s("b").is_empty() {
            return None;
        }
        let scale = c["scale"].as_f64().filter(|v| *v > 0.0).unwrap_or(1.0);
        m.derived = Some(Derived {
            op,
            a: s("a"),
            b: s("b"),
            scale,
        });
        return Some(m);
    }
    let object = objects.iter().find(|o| o.id == s("object"))?;
    let (t, _) = engine.target(object).ok()?;
    let known = |f: &str| {
        t.fields.contains_key(f)
            || f.strip_prefix("ai:")
                .is_some_and(|id| t.ai.contains_key(id))
    };
    m.calc = "aggregate".into();
    m.object = object.id.clone();
    m.agg = s("agg");
    if !AGGS.contains(&m.agg.as_str()) {
        return None;
    }
    let field = s("field");
    m.field = (!field.is_empty()).then_some(field);
    if m.agg == "percentile" {
        let p = c["percentile"].as_f64().unwrap_or(0.0) as u32;
        m.percentile = Some(if PERCENTILES.contains(&p) { p } else { 90 });
    }
    if m.agg == "sla" {
        m.sla = Some(Sla {
            start: s("sla_start"),
            end: s("sla_end"),
            minutes: c["sla_minutes"].as_f64().unwrap_or(60.0).max(0.0),
            goal: None,
        });
        m.field = None;
    }
    m.filters = c["filters"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|f| serde_json::from_value::<Filter>(f.clone()).ok())
        .filter(|f| known(&f.field) && FILTER_OPS.contains(&f.op.as_str()))
        .take(5)
        .collect();
    m.by = c["by"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .filter(|f| known(f))
        .map(String::from)
        .take(3)
        .collect();
    let spec = AggSpec {
        agg: &m.agg,
        percentile: m.percentile,
        field: m.field.as_deref(),
        sla: m.sla.as_ref(),
        filters: &m.filters,
        time: None,
        from: None,
        to_excl: None,
        grain: None,
        by: None,
    };
    query::aggregate(&t, &spec).ok()?;
    Some(m)
}

/// One value over all rows, for the candidate list. Derived candidates look up names among the others.
pub fn preview_total(
    engine: &Engine,
    m: &Metric,
    by_name: &HashMap<String, Metric>,
    depth: u8,
) -> Option<f64> {
    if depth > 4 {
        return None;
    }
    if let Some(d) = &m.derived {
        let find = |r: &str| {
            by_name
                .get(r)
                .cloned()
                .or_else(|| engine.store.metric(r))
                .or_else(|| engine.store.metrics().into_iter().find(|x| x.name == r))
        };
        let a = preview_total(engine, &find(&d.a)?, by_name, depth + 1);
        let b = preview_total(engine, &find(&d.b)?, by_name, depth + 1);
        let wrap = |v: Option<f64>| crate::data::engine::Series {
            points: vec![],
            total: v,
        };
        return combine(&d.op, d.scale, &wrap(a), &wrap(b)).total;
    }
    let object = engine.store.object(&m.object)?;
    let (t, _) = engine.target(&object).ok()?;
    let spec = AggSpec {
        agg: &m.agg,
        percentile: m.percentile,
        field: m.field.as_deref(),
        sla: m.sla.as_ref(),
        filters: &m.filters,
        time: None,
        from: None,
        to_excl: None,
        grain: None,
        by: None,
    };
    let built = query::aggregate(&t, &spec).ok()?;
    let rows = engine.run(&t, &built.sql, &built.params, &[0]).ok()?;
    if built.raw_values {
        let mut v: Vec<f64> = rows.iter().filter_map(|r| r.first()?.as_f64()).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        return query::percentile(&v, m.percentile.unwrap_or(50) as f64 / 100.0);
    }
    rows.first()?.first()?.as_f64()
}
