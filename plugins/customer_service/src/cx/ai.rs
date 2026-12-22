//! Model prompts: type lists from a sample (dynamic VOC), the AI properties of each conversation and quality checks.
//! Model answers are checked here: unknown types become empty, scores are clamped, evidence must be a real line.
use crate::cx::model::{Criterion, QaCriteria, QaItem, Types};
use crate::cx::store::Ai;
use crate::data::ai::language_name;
use serde_json::{Value, json};

pub fn suggest_system(lang: &str) -> String {
    format!(
        "You read customer service conversations of one company and propose the categories its team will report on. \
Return three lists in {}: q_type (what the customer asks or complains about, 4 to 10 short names such as 'delivery delay'), \
service_type (which product, service or feature it is about, 2 to 8), customer_type (who the customer is, such as new or \
repeat buyer, 2 to 5). Names are short noun phrases a team would put on a chart. No numbering, no duplicates.",
        language_name(lang)
    )
}

pub fn suggest_schema() -> Value {
    let list =
        json!({ "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 10 });
    json!({ "type": "object", "properties": { "q_type": list, "service_type": list, "customer_type": list },
        "required": ["q_type", "service_type", "customer_type"], "additionalProperties": false })
}

pub fn parse_types(v: &Value) -> Option<Types> {
    let list = |k: &str| -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for s in v[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let s = crate::util::clip(s, 40);
            if !s.is_empty() && !out.contains(&s) {
                out.push(s);
            }
        }
        out.truncate(12);
        out
    };
    let t = Types {
        q_type: list("q_type"),
        service_type: list("service_type"),
        customer_type: list("customer_type"),
        suggested: true,
        updated_at: crate::util::now(),
    };
    (!t.q_type.is_empty()).then_some(t)
}

pub fn classify_system(lang: &str, types: &Types) -> String {
    format!(
        "You label customer service conversations. For each item return: q_type, service_type and customer_type, each one \
value copied exactly from its list or an empty string when none fits; angry (true when the customer is hostile, threatens a \
complaint to an authority, a lawsuit, a public post or a chargeback, or swears); sent_in (the customer's mood in their first \
messages) and sent_out (in their last messages), each positive, neutral or negative; summary with ask (what the customer \
wanted), done (what the agent did and the result) and note (anything unusual, or empty), each one short sentence in {lang}; \
keywords: up to 3 complaint keywords in {lang}, short noun phrases (empty when there is no complaint).\n\
q_type list: {q}\nservice_type list: {s}\ncustomer_type list: {c}",
        lang = language_name(lang),
        q = json!(types.q_type),
        s = json!(types.service_type),
        c = json!(types.customer_type),
    )
}

pub fn classify_schema() -> Value {
    let s = json!({ "type": "string" });
    let mood = json!({ "type": "string", "enum": ["positive", "neutral", "negative"] });
    json!({ "type": "object", "properties": { "items": { "type": "array", "items": { "type": "object", "properties": {
        "id": s, "q_type": s, "service_type": s, "customer_type": s, "angry": { "type": "boolean" },
        "sent_in": mood, "sent_out": mood,
        "summary": { "type": "object", "properties": { "ask": s, "done": s, "note": s }, "required": ["ask", "done", "note"], "additionalProperties": false },
        "keywords": { "type": "array", "items": s, "maxItems": 3 }
    }, "required": ["id", "q_type", "service_type", "customer_type", "angry", "sent_in", "sent_out", "summary", "keywords"],
    "additionalProperties": false } } }, "required": ["items"], "additionalProperties": false })
}

fn pick(v: &Value, list: &[String]) -> Option<String> {
    let s = v.as_str()?.trim();
    list.iter().find(|x| x.as_str() == s).cloned()
}

fn mood(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| ["positive", "neutral", "negative"].contains(s))
        .map(String::from)
}

/// Model items by conversation id. Values outside the lists are dropped.
pub fn parse_classified(v: &Value, types: &Types) -> Vec<(String, Ai)> {
    let at = crate::util::now();
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|it| {
            let id = it["id"].as_str()?.to_string();
            let clip = |k: &str| crate::util::clip(it["summary"][k].as_str().unwrap_or_default(), 200);
            let mut keywords: Vec<String> = vec![];
            for k in it["keywords"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let k = crate::util::clip(k, 30);
                if !k.is_empty() && !keywords.contains(&k) {
                    keywords.push(k);
                }
            }
            keywords.truncate(3);
            Some((
                id,
                Ai {
                    q_type: pick(&it["q_type"], &types.q_type),
                    service_type: pick(&it["service_type"], &types.service_type),
                    customer_type: pick(&it["customer_type"], &types.customer_type),
                    angry: it["angry"].as_bool(),
                    sent_in: mood(&it["sent_in"]),
                    sent_out: mood(&it["sent_out"]),
                    summary: json!({ "ask": clip("ask"), "done": clip("done"), "note": clip("note") }),
                    keywords,
                    fixed: vec![],
                    at: at.clone(),
                    error: None,
                },
            ))
        })
        .collect()
}

pub fn qa_system(c: &QaCriteria, lang: &str) -> String {
    let items: Vec<Value> = c
        .items
        .iter()
        .map(|x| json!({ "id": x.id, "name": x.name, "rule": x.rule, "max": x.weight, "good_example": x.good, "bad_example": x.bad, "score_bands": x.bands }))
        .collect();
    format!(
        "You check the quality of one customer service conversation. Lines are numbered; `agent` lines are the agent's. \
Score each criterion from 0 to its max using its rule, examples and score bands. For each give a one-sentence reason in {} \
(say what was missing when the score is below max) and the numbers of the lines it rests on. Then list agent lines that use a \
forbidden phrase{}.\nCriteria: {}\nForbidden phrases: {}",
        language_name(lang),
        if c.context {
            ", only where it is really rude or dismissive in that context"
        } else {
            ""
        },
        json!(items),
        json!(c.forbidden)
    )
}

pub fn qa_schema() -> Value {
    json!({ "type": "object", "properties": {
        "items": { "type": "array", "items": { "type": "object", "properties": {
            "id": { "type": "string" }, "score": { "type": "number" }, "reason": { "type": "string" },
            "lines": { "type": "array", "items": { "type": "integer" }, "maxItems": 3 } },
            "required": ["id", "score", "reason", "lines"], "additionalProperties": false } },
        "forbidden": { "type": "array", "items": { "type": "object", "properties": {
            "line": { "type": "integer" }, "phrase": { "type": "string" } }, "required": ["line", "phrase"], "additionalProperties": false } }
    }, "required": ["items", "forbidden"], "additionalProperties": false })
}

/// The model's scores, kept inside each criterion's range. Evidence lines that do not exist are dropped.
pub fn parse_qa(v: &Value, items: &[Criterion], lines: usize) -> (Vec<QaItem>, Vec<(i64, String)>) {
    let mut out = vec![];
    for c in items {
        let got = v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| x["id"].as_str() == Some(c.id.as_str()));
        let score = got
            .and_then(|g| g["score"].as_f64())
            .unwrap_or(0.0)
            .clamp(0.0, c.weight)
            .round();
        out.push(QaItem {
            criterion: c.id.clone(),
            name: c.name.clone(),
            score,
            max: c.weight,
            reason: got
                .map(|g| crate::util::clip(g["reason"].as_str().unwrap_or_default(), 300))
                .unwrap_or_default(),
            evidence: got
                .map(|g| {
                    g["lines"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .filter(|n| *n >= 1 && *n as usize <= lines)
                        .collect()
                })
                .unwrap_or_default(),
            edited: false,
            model_score: Some(score),
        });
    }
    let forbidden = v["forbidden"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            Some((
                f["line"]
                    .as_i64()
                    .filter(|n| *n >= 1 && *n as usize <= lines)?,
                crate::util::clip(f["phrase"].as_str()?, 60),
            ))
        })
        .collect();
    (out, forbidden)
}

/// The forbidden-phrase line of a result: minus `penalty` per phrase found.
pub fn forbidden_item(found: &[(i64, String)], penalty: f64) -> QaItem {
    QaItem {
        criterion: "forbidden".into(),
        name: String::new(),
        score: -(found.len() as f64) * penalty.abs(),
        max: 0.0,
        reason: found
            .iter()
            .map(|(_, p)| format!("'{p}'"))
            .collect::<Vec<_>>()
            .join(", "),
        evidence: found.iter().map(|(n, _)| *n).collect(),
        edited: false,
        model_score: None,
    }
}

/// Total = criteria scores on a 100 scale, plus the (negative) forbidden-phrase line, between 0 and 100.
pub fn qa_total(items: &[QaItem]) -> f64 {
    let (sum, max) = items
        .iter()
        .filter(|i| i.criterion != "forbidden")
        .fold((0.0, 0.0), |(s, m), i| (s + i.score, m + i.max));
    let scaled = if max > 0.0 { sum / max * 100.0 } else { 0.0 };
    let off: f64 = items
        .iter()
        .filter(|i| i.criterion == "forbidden")
        .map(|i| i.score)
        .sum();
    (scaled + off).clamp(0.0, 100.0)
}

/// A new check keeps every score a person changed.
pub fn keep_edits(new: &mut [QaItem], old: &[QaItem]) {
    for n in new.iter_mut() {
        if let Some(o) = old.iter().find(|o| o.criterion == n.criterion && o.edited) {
            n.model_score = Some(n.score);
            n.score = o.score;
            n.edited = true;
            n.reason = o.reason.clone();
        }
    }
}

/// The start and the end of a long conversation: what it is about, and how it stands now.
pub fn both_ends(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.trim().to_string();
    }
    let head: String = s.chars().take(max / 3).collect();
    let tail: String = s.chars().skip(n - (max - max / 3)).collect();
    format!("{head}\n...\n{tail}")
}

pub fn transcript(messages: &[(i64, crate::cx::model::Message)]) -> String {
    messages
        .iter()
        .filter(|(_, m)| m.sender == "customer" || m.sender == "agent")
        .map(|(n, m)| format!("{n} {}: {}", m.sender, crate::util::clip(&m.text, 600)))
        .collect::<Vec<_>>()
        .join("\n")
}
