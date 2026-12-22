//! The inquiry template: once conversations arrive, the data section gets a `cx` source over the
//! `cx_inquiry_rows` view, an inquiry object and the nine base metrics. Each metric reads the derived columns
//! that `metrics.rs` also adds up, so dashboards, alerts and the CX screens show the same values.
use crate::data::model::{Column, Filter, Metric, Object, Property, Source, TableInfo};
use crate::data::store::{Docs, Store};
use crate::text::Texts;
use crate::util::now;
use serde_json::json;

/// Metric id, text key, aggregate, field, fixed filters, unit and good direction.
pub type MetricDef = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static [(&'static str, f64)],
    &'static str,
    &'static str,
);

pub const SOURCE: &str = "cx";
pub const OBJECT: &str = "cx_inquiry";
pub const VIEW: &str = "cx_inquiry_rows";

/// View columns: name, kind, and whether it is a category people filter by.
pub const COLUMNS: [(&str, &str); 31] = [
    ("id", "text"),
    ("source", "text"),
    ("channel", "text"),
    ("status", "text"),
    ("created_at", "date"),
    ("direction", "text"),
    ("inbound", "number"),
    ("answered", "number"),
    ("frt_min", "number"),
    ("handle_min", "number"),
    ("resolve_min", "number"),
    ("sla_met", "number"),
    ("cost", "number"),
    ("csat", "number"),
    ("recontact", "number"),
    ("answered_pct", "number"),
    ("angry_pct", "number"),
    ("recontact_pct", "number"),
    ("sla_pct", "number"),
    ("angry", "number"),
    ("q_type", "text"),
    ("service_type", "text"),
    ("customer_type", "text"),
    ("sent_in", "text"),
    ("sent_out", "text"),
    ("agent", "text"),
    ("affiliation", "text"),
    ("product", "text"),
    ("subject", "text"),
    ("customer", "text"),
    ("tags", "text"),
];

fn columns() -> Vec<Column> {
    COLUMNS
        .iter()
        .filter(|(n, _)| !["customer", "tags"].contains(n))
        .map(|(n, k)| Column {
            name: n.to_string(),
            kind: k.to_string(),
        })
        .collect()
}

pub fn table(store: &Store) -> Result<TableInfo, String> {
    let rows: i64 = store
        .conn()?
        .query_row(&format!("SELECT count(*) FROM {VIEW}"), [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(TableInfo {
        name: "inquiries".into(),
        sql: VIEW.into(),
        columns: columns(),
        rows,
    })
}

/// (id, text key, aggregate, field, extra filters, unit key, good direction)
pub const METRICS: [MetricDef; 9] = [
    (
        "cx_inquiries",
        "inquiries",
        "count",
        None,
        &[],
        "count",
        "down",
    ),
    (
        "cx_answer_rate",
        "answer_rate",
        "avg",
        Some("answered_pct"),
        &[],
        "pct",
        "up",
    ),
    (
        "cx_frt",
        "frt",
        "avg",
        Some("frt_min"),
        &[("answered", 1.0)],
        "min",
        "down",
    ),
    (
        "cx_handle",
        "handle",
        "avg",
        Some("handle_min"),
        &[],
        "min",
        "down",
    ),
    (
        "cx_resolve",
        "resolve",
        "avg",
        Some("resolve_min"),
        &[],
        "min",
        "down",
    ),
    ("cx_cost", "cost", "avg", Some("cost"), &[], "money", "down"),
    ("cx_csat", "csat", "avg", Some("csat"), &[], "point", "up"),
    (
        "cx_angry_rate",
        "angry_rate",
        "avg",
        Some("angry_pct"),
        &[],
        "pct",
        "down",
    ),
    (
        "cx_recontact_rate",
        "recontact_rate",
        "avg",
        Some("recontact_pct"),
        &[],
        "pct",
        "down",
    ),
];

pub fn metric_defs(texts: &Texts, lang: &str) -> Vec<Metric> {
    METRICS
        .iter()
        .map(|(id, key, agg, field, extra, unit, good)| {
            let mut filters = vec![Filter {
                field: "inbound".into(),
                op: "eq".into(),
                values: vec![json!(1)],
            }];
            for (f, v) in extra.iter() {
                filters.push(Filter {
                    field: f.to_string(),
                    op: "eq".into(),
                    values: vec![json!(v)],
                });
            }
            Metric {
                id: id.to_string(),
                name: texts.t(lang, &format!("metric.{key}"), &[]),
                description: texts.t(lang, &format!("metric.{key}_def"), &[]),
                calc: "aggregate".into(),
                object: OBJECT.into(),
                agg: agg.to_string(),
                field: field.map(String::from),
                filters,
                time: Some("created_at".into()),
                grain: "day".into(),
                unit: texts.t(lang, &format!("unit.{unit}"), &[]),
                good_direction: good.to_string(),
                updated_at: now(),
                ..Default::default()
            }
        })
        .collect()
}

/// What 0.2.0 wrote as the description of handling time, in each language.
const OLD_HANDLE_DEFS: [&str; 7] = [
    "Minutes from the first reply to closing, or call minutes for phone.",
    "最初の返信から完了までの分数です。電話は通話時間(分)です。",
    "从首次回复到关闭的分钟数，电话为通话分钟数。",
    "첫 답부터 종결까지의 분이에요. 전화는 통화 시간이에요.",
    "Minutos desde la primera respuesta hasta el cierre, o minutos de llamada en teléfono.",
    "Minutes entre la première réponse et la clôture, ou minutes d’appel pour le téléphone.",
    "Minutos desde a primeira resposta até o encerramento, ou minutos de ligação no telefone.",
];

/// Makes the source, object and metrics the first time, and keeps the row count current after that.
/// Metrics a person removed are not made again.
pub fn ensure(store: &Store, texts: &Texts, lang: &str) -> Result<bool, String> {
    let info = table(store)?;
    if info.rows == 0 && store.source(SOURCE).is_none() {
        return Ok(false);
    }
    let created = store.source(SOURCE).is_none();
    let mut src = store.source(SOURCE).unwrap_or_else(|| Source {
        id: SOURCE.into(),
        name: texts.t(lang, "template.source", &[]),
        kind: "cx".into(),
        schedule: "none".into(),
        status: "ok".into(),
        added_at: now(),
        header: true,
        ..Default::default()
    });
    src.tables = vec![info];
    src.status = "ok".into();
    src.error = None;
    src.synced_at = Some(now());
    store.put(Docs::Sources, SOURCE, &src)?;
    if store.object(OBJECT).is_none() {
        let o = Object {
            id: OBJECT.into(),
            name: texts.t(lang, "template.object", &[]),
            source: SOURCE.into(),
            table: "inquiries".into(),
            key: "id".into(),
            time: Some("created_at".into()),
            status_column: Some("status".into()),
            properties: columns()
                .iter()
                .map(|c| Property {
                    column: c.name.clone(),
                    name: texts.t(lang, &format!("col.{}", c.name), &[]),
                    kind: if [
                        "channel",
                        "status",
                        "direction",
                        "q_type",
                        "service_type",
                        "customer_type",
                        "sent_in",
                        "sent_out",
                        "agent",
                        "affiliation",
                        "product",
                        "source",
                    ]
                    .contains(&c.name.as_str())
                    {
                        "category".into()
                    } else {
                        c.kind.clone()
                    },
                    group: String::new(),
                })
                .collect(),
            updated_at: now(),
            ..Default::default()
        };
        store.put(Docs::Objects, OBJECT, &o)?;
    }
    // Handling time meant something else before 0.3.0. A description a person wrote stays.
    if let Some(mut m) = store.metric("cx_handle")
        && OLD_HANDLE_DEFS.contains(&m.description.as_str())
    {
        m.description = texts.t(lang, "metric.handle_def", &[]);
        store.put(Docs::Metrics, "cx_handle", &m)?;
    }
    if created {
        for m in metric_defs(texts, lang) {
            if store.metric(&m.id).is_none() {
                store.put(Docs::Metrics, &m.id.clone(), &m)?;
            }
        }
    }
    Ok(created)
}
