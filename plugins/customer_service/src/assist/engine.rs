//! Pure parts: evidence windows and breakdowns, prompts, checks on what the model returned, task text.
//! No I/O here so the rules can be tested without the host.
use crate::assist::model::*;
use crate::text::Texts;
use crate::util::format_value;
use crate::util::{short_number, signed_pct};
use chrono::{Duration, NaiveDate};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub struct W<'a> {
    pub texts: &'a Texts,
    pub lang: &'a str,
}

impl W<'_> {
    pub fn t(&self, key: &str, vars: &[(&str, String)]) -> String {
        self.texts.t(self.lang, key, vars)
    }
    pub fn fmt(&self, v: f64, unit: &str) -> String {
        format_value(v, unit, self.lang)
    }
}

// ---------- windows ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    /// Grain sent to `query`.
    pub grain: &'static str,
    pub cur_from: NaiveDate,
    pub cur_to: NaiveDate,
    pub prev_from: NaiveDate,
    pub prev_to: NaiveDate,
}

/// The period looked at and the same length before it, ending on `end`.
/// Day and hour: 7 days. Week: 4 weeks. Month: 90 days.
pub fn windows(grain: &str, end: NaiveDate) -> Win {
    let (days, g) = match grain {
        "week" => (28, "week"),
        "month" => (90, "month"),
        _ => (7, "day"),
    };
    let cur_from = end - Duration::days(days - 1);
    let prev_to = cur_from - Duration::days(1);
    Win {
        grain: g,
        cur_from,
        cur_to: end,
        prev_from: prev_to - Duration::days(days - 1),
        prev_to,
    }
}

/// The date part of a bucket (`2026-12-21`, `2026-12-21T09:00`) or an RFC 3339 time.
pub fn date_of(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

/// Counts and sums add up over buckets and groups; averages, percentiles, SLA and ratios do not.
pub fn additive(kind: &str) -> bool {
    kind == "count" || kind == "sum"
}

/// Per-group value over a `query` result with `by`. Additive kinds add the buckets; the others take the
/// mean of the buckets, which is close but not exact.
pub fn group_totals(series: &Value, additive: bool) -> Vec<(String, f64)> {
    let mut sums: Vec<(String, f64, u32)> = vec![];
    for p in series.as_array().into_iter().flatten() {
        let Some(v) = p["value"].as_f64() else {
            continue;
        };
        let g = match &p["by"] {
            Value::String(s) => s.clone(),
            Value::Null => continue,
            other => other.to_string(),
        };
        match sums.iter_mut().find(|x| x.0 == g) {
            Some(x) => {
                x.1 += v;
                x.2 += 1;
            }
            None => sums.push((g, v, 1)),
        }
    }
    sums.into_iter()
        .map(|(g, s, n)| (g, if additive { s } else { s / n as f64 }))
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mover {
    pub group: String,
    pub cur: Option<f64>,
    pub prev: Option<f64>,
    pub delta: f64,
}

/// Groups that moved the most between the two periods, largest change first.
pub fn movers(cur: &[(String, f64)], prev: &[(String, f64)], take: usize) -> Vec<Mover> {
    let mut names: Vec<&String> = cur.iter().map(|x| &x.0).collect();
    for (g, _) in prev {
        if !names.contains(&g) {
            names.push(g);
        }
    }
    let get = |list: &[(String, f64)], g: &str| list.iter().find(|x| x.0 == g).map(|x| x.1);
    let mut out: Vec<Mover> = names
        .into_iter()
        .map(|g| {
            let (c, p) = (get(cur, g), get(prev, g));
            Mover {
                group: g.clone(),
                cur: c,
                prev: p,
                delta: c.unwrap_or(0.0) - p.unwrap_or(0.0),
            }
        })
        .filter(|m| m.delta != 0.0 && m.cur.is_some())
        .collect();
    out.sort_by(|a, b| {
        b.delta
            .abs()
            .partial_cmp(&a.delta.abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(take);
    out
}

/// Change from `prev` to `cur`: percentage points for `%` metrics, a signed percent otherwise.
pub fn change_text(cur: f64, prev: f64, unit: &str, w: &W) -> Option<String> {
    if unit.trim() == "%" {
        let d = ((cur - prev) * 100.0).round() / 100.0;
        let n = if d > 0.0 {
            format!("+{}", short_number(d))
        } else {
            short_number(d)
        };
        return Some(w.t("ev.pp", &[("value", n)]));
    }
    if prev == 0.0 {
        return None;
    }
    Some(signed_pct((cur - prev) / prev.abs() * 100.0))
}

// ---------- metric evidence ----------

#[derive(Clone, Debug, Default)]
pub struct MetricFacts {
    pub name: String,
    pub unit: String,
    pub target: Option<f64>,
    pub cur: Option<f64>,
    pub prev: Option<f64>,
    /// (field label, unit of the split values, movers)
    pub breakdowns: Vec<(String, String, Vec<Mover>)>,
}

fn ev(id: String, label: String, value: String) -> Ev {
    Ev {
        id,
        ev: Evidence {
            kind: "metric".into(),
            label,
            value: Some(value),
            ..Default::default()
        },
        text: String::new(),
    }
}

/// Numbered metric evidence starting at `m{first}`: value, target, previous period, change, top movers.
pub fn metric_evidence(f: &MetricFacts, w: &W, first: usize) -> Vec<Ev> {
    let mut out = vec![];
    let mut push = |label: String, value: String| {
        let id = format!("m{}", first + out.len());
        out.push(ev(id, label, value));
    };
    if let Some(c) = f.cur {
        push(f.name.clone(), w.fmt(c, &f.unit));
    }
    if let Some(t) = f.target {
        push(
            w.t("ev.target", &[("name", f.name.clone())]),
            w.fmt(t, &f.unit),
        );
    }
    if let (Some(c), Some(p)) = (f.cur, f.prev) {
        push(
            w.t("ev.prev", &[("name", f.name.clone())]),
            w.fmt(p, &f.unit),
        );
        if let Some(ch) = change_text(c, p, &f.unit, w) {
            push(w.t("ev.change", &[("name", f.name.clone())]), ch);
        }
    }
    for (field, unit, list) in &f.breakdowns {
        for m in list {
            let Some(c) = m.cur else { continue };
            let value = match m.prev.and_then(|p| change_text(c, p, unit, w)) {
                Some(ch) => w.t("ev.mover", &[("value", w.fmt(c, unit)), ("change", ch)]),
                None => w.t("ev.mover_new", &[("value", w.fmt(c, unit))]),
            };
            push(
                w.t(
                    "ev.group",
                    &[("field", field.clone()), ("group", m.group.clone())],
                ),
                value,
            );
        }
    }
    out
}

/// A passage from the documents or app knowledge as evidence.
pub fn doc_ev(id: String, label: String, path: String, text: String, memory: bool) -> Ev {
    Ev {
        id,
        ev: Evidence {
            kind: "doc".into(),
            label,
            value: None,
            path: Some(path),
            source: memory.then(|| "memory".to_string()),
        },
        text: clip(&text, 700),
    }
}

pub fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// Evidence as the model reads it.
pub fn evidence_input(pool: &[Ev]) -> Vec<Value> {
    pool.iter()
        .map(|e| {
            let mut v = json!({ "id": e.id, "kind": if e.ev.source.as_deref() == Some("memory") { "knowledge" } else { e.ev.kind.as_str() }, "label": e.ev.label });
            if let Some(x) = &e.ev.value {
                v["value"] = json!(x);
            }
            if !e.text.is_empty() {
                v["text"] = json!(e.text);
            }
            v
        })
        .collect()
}

// ---------- numbers in model text ----------

/// Numbers written in a text, without thousands separators or trailing zeros: `1,240.50원` gives `1240.5`.
pub fn numbers(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut tok = String::new();
        while i < chars.len() {
            let c = chars[i];
            if c.is_ascii_digit() {
                tok.push(c);
            } else if (c == ',' || c == '.') && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()
            {
                if c == '.' {
                    tok.push('.');
                }
            } else {
                break;
            }
            i += 1;
        }
        if tok.contains('.') {
            tok = tok.trim_end_matches('0').trim_end_matches('.').to_string();
        }
        let tok = tok.trim_start_matches('0');
        let tok = if tok.is_empty() || tok.starts_with('.') {
            format!("0{tok}")
        } else {
            tok.to_string()
        };
        out.push(tok);
    }
    out
}

/// Numbers people would read as data: two digits or more, or with decimals. `2주`, `1명` are left alone.
fn significant(n: &str) -> bool {
    n.contains('.') || n.trim_start_matches('0').len() >= 2
}

pub fn allowed_numbers<'a>(texts: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    texts.into_iter().flat_map(numbers).collect()
}

pub fn unsupported(text: &str, allowed: &HashSet<String>) -> Vec<String> {
    numbers(text)
        .into_iter()
        .filter(|n| significant(n) && !allowed.contains(n))
        .collect()
}

fn pool_texts(pool: &[Ev]) -> Vec<String> {
    pool.iter()
        .flat_map(|e| {
            [
                e.ev.label.clone(),
                e.ev.value.clone().unwrap_or_default(),
                e.text.clone(),
            ]
        })
        .collect()
}

fn cited(v: &Value, pool: &[Ev]) -> Vec<Evidence> {
    let mut seen = HashSet::new();
    let ids: Vec<String> = match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| {
                x.as_str()
                    .map(String::from)
                    .or_else(|| x["id"].as_str().map(String::from))
            })
            .collect(),
        _ => vec![],
    };
    ids.into_iter()
        .filter(|id| seen.insert(id.trim().to_string()))
        .filter_map(|id| {
            pool.iter()
                .find(|e| e.id == id.trim())
                .map(|e| e.ev.clone())
        })
        .collect()
}

// ---------- recommendations ----------

pub const RECOMMEND_SYSTEM: &str = "You suggest responses to a business metric problem for a small team. \
Give 2 or 3 options. Each option is one concrete response with a short title, why it fits, 2 to 4 steps someone can start today, \
the expected effect and the main risk. Rest every option on the evidence list: put the ids of the evidence it uses in `evidence`, never in the sentences \
(at least one). Metric evidence covers all of `period`, while an alert covers one bucket at its end, so the two numbers differ by design: \
never call that a measurement or definition problem. Never write a number that is not in the evidence or the context: no invented counts, rates, amounts or dates in \
`title`, `why`, `steps` or `risk`. `effect` may give an estimate only when it follows from the evidence; otherwise describe the \
effect in words and do not mention that there is no estimate. Write every text in the language given in `language`. Plain sentences, no greetings, no markdown, no emojis.";

pub const IDEAS_SYSTEM: &str = "You suggest ideas for a goal a small team gives, from business metrics and documents. \
Give 3 to 5 ideas. Each idea is one short sentence that names a concrete action. Put the ids of the evidence each idea rests on in \
`evidence` (at least one). Never write a number that is not in the evidence. Write in the language given in `language`. \
No greetings, no markdown, no emojis.";

pub fn options_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "options": {
                "type": "array", "minItems": 1, "maxItems": 3,
                "items": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "why": { "type": "string" },
                        "evidence": { "type": "array", "items": { "type": "string" } },
                        "steps": { "type": "array", "items": { "type": "string" }, "maxItems": 6 },
                        "effect": { "type": "string" },
                        "risk": { "type": "string" }
                    },
                    "required": ["title", "why", "evidence", "steps", "effect", "risk"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["options"],
        "additionalProperties": false
    })
}

pub fn ideas_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "ideas": {
                "type": "array", "minItems": 1, "maxItems": 5,
                "items": {
                    "type": "object",
                    "properties": { "idea": { "type": "string" }, "evidence": { "type": "array", "items": { "type": "string" } } },
                    "required": ["idea", "evidence"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["ideas"],
        "additionalProperties": false
    })
}

fn line(v: &Value, n: usize) -> String {
    clip(
        &v.as_str().unwrap_or_default().replace(['\n', '\r'], " "),
        n,
    )
}

/// Drops evidence ids the model wrote into a sentence: `(m5)` goes, `(m1, 40.65)` becomes `(40.65)`.
pub fn without_ids(text: &str, pool: &[Ev]) -> String {
    let is_id = |x: &str| pool.iter().any(|e| e.id == x);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(['(', '[']) {
        let (open, close) = if rest[i..].starts_with('(') {
            ('(', ')')
        } else {
            ('[', ']')
        };
        let Some(end) = rest[i..].find(close).map(|e| i + e) else {
            break;
        };
        let parts: Vec<&str> = rest[i + 1..end].split(',').map(str::trim).collect();
        let kept: Vec<&str> = parts
            .iter()
            .copied()
            .filter(|p| p.is_empty() || !p.split_whitespace().all(is_id))
            .collect();
        if kept.len() == parts.len() {
            out.push_str(&rest[..=end]);
        } else if kept.is_empty() {
            out.push_str(rest[..i].trim_end());
        } else {
            out.push_str(&rest[..i]);
            out.push(open);
            out.push_str(&kept.join(", "));
            out.push(close);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Options the model returned, kept only when they cite evidence and use no number outside it.
/// Returns the options (numbered from 1) and how many were dropped.
pub fn options_from(v: &Value, pool: &[Ev], context: &[String]) -> (Vec<Opt>, u32) {
    let texts = pool_texts(pool);
    let allowed = allowed_numbers(texts.iter().chain(context).map(String::as_str));
    let mut out = vec![];
    let mut dropped = 0;
    for o in v["options"].as_array().into_iter().flatten() {
        let clean = |v: &Value, n: usize| clip(&without_ids(&line(v, n * 2), pool), n);
        let title = clean(&o["title"], 120);
        let evidence = cited(&o["evidence"], pool);
        let why = clean(&o["why"], 600);
        let steps: Vec<Step> = str_list(&o["steps"])
            .into_iter()
            .take(6)
            .map(|s| Step {
                text: clip(&without_ids(&s, pool), 300),
                on: true,
            })
            .collect();
        let risk = clean(&o["risk"], 300);
        let checked = [title.as_str(), why.as_str(), risk.as_str()]
            .into_iter()
            .chain(steps.iter().map(|s| s.text.as_str()));
        let bad = checked
            .flat_map(|t| unsupported(t, &allowed))
            .next()
            .is_some();
        if title.is_empty() || evidence.is_empty() || bad || out.len() >= 3 {
            dropped += 1;
            continue;
        }
        out.push(Opt {
            n: out.len() as u32 + 1,
            title,
            why,
            evidence,
            steps,
            effect: clean(&o["effect"], 300),
            risk,
            ..Default::default()
        });
    }
    (out, dropped)
}

pub fn ideas_from(v: &Value, pool: &[Ev], context: &[String]) -> (Vec<Idea>, u32) {
    let texts = pool_texts(pool);
    let allowed = allowed_numbers(texts.iter().chain(context).map(String::as_str));
    let mut out = vec![];
    let mut dropped = 0;
    for o in v["ideas"].as_array().into_iter().flatten() {
        let idea = clip(&without_ids(&line(&o["idea"], 600), pool), 300);
        let evidence = cited(&o["evidence"], pool);
        if idea.is_empty()
            || evidence.is_empty()
            || !unsupported(&idea, &allowed).is_empty()
            || out.len() >= 5
        {
            dropped += 1;
            continue;
        }
        out.push(Idea {
            n: out.len() as u32 + 1,
            idea,
            evidence,
            ..Default::default()
        });
    }
    (out, dropped)
}

// ---------- tasks ----------

fn evidence_line(e: &Evidence, w: &W) -> String {
    match (&e.value, &e.path) {
        (Some(v), _) => format!("{} {}", e.label, v),
        (None, Some(p)) if e.source.as_deref() == Some("memory") => {
            w.t("ev.knowledge", &[("title", e.label.clone())])
        }
        (None, Some(p)) => p.clone(),
        _ => e.label.clone(),
    }
}

/// `app.capture` text: the first line is the title, then why, the checked steps, effect, risk and evidence.
pub fn option_task_text(o: &Opt, w: &W) -> String {
    let mut lines = vec![o.title.clone()];
    if !o.why.is_empty() {
        lines.push(format!("{}: {}", w.t("task.why", &[]), o.why));
    }
    let steps: Vec<&Step> = o
        .steps
        .iter()
        .filter(|s| s.on && !s.text.trim().is_empty())
        .collect();
    if !steps.is_empty() {
        lines.push(format!("{}:", w.t("task.steps", &[])));
        lines.extend(steps.iter().map(|s| format!("- {}", s.text.trim())));
    }
    if !o.effect.is_empty() {
        lines.push(format!("{}: {}", w.t("task.effect", &[]), o.effect));
    }
    if !o.risk.is_empty() {
        lines.push(format!("{}: {}", w.t("task.risk", &[]), o.risk));
    }
    if !o.evidence.is_empty() {
        lines.push(format!(
            "{}: {}",
            w.t("task.evidence", &[]),
            o.evidence
                .iter()
                .map(|e| evidence_line(e, w))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    lines.join("\n")
}

pub fn idea_task_text(i: &Idea, w: &W) -> String {
    let mut lines = vec![i.idea.clone()];
    if !i.evidence.is_empty() {
        lines.push(format!(
            "{}: {}",
            w.t("task.evidence", &[]),
            i.evidence
                .iter()
                .map(|e| evidence_line(e, w))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    lines.join("\n")
}

// ---------- repeat decisions ----------

pub const JUDGE_SYSTEM: &str = "You help a person make the same decision for each new record. \
For each record in `records`, pick the most fitting choice from `choices`, exactly as written, give a short reason that points at \
the record's own fields, and say how sure you are from 0 to 100. Add up to two other choices that could also fit, with their own \
numbers. Follow `guide` and decide the way the person did in `examples` (their past choices, newest first). Do not invent facts \
that are not in the record. Write reasons in the language given in `language`, one short line, no markdown.";

pub fn judge_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" },
                        "choice": { "type": "string" },
                        "why": { "type": "string" },
                        "confidence": { "type": "number" },
                        "alts": { "type": "array", "maxItems": 2, "items": { "type": "object", "properties": { "choice": { "type": "string" }, "confidence": { "type": "number" } }, "required": ["choice", "confidence"], "additionalProperties": false } }
                    },
                    "required": ["key", "choice", "why", "confidence", "alts"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["items"],
        "additionalProperties": false
    })
}

/// Record fields for a prompt: at most 20, long text cut.
pub fn compact_row(row: &Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(o) = row.as_object() {
        for (k, v) in o.iter().take(20) {
            let v = match v {
                Value::String(s) => json!(clip(s, 300)),
                Value::Null => continue,
                other => other.clone(),
            };
            out.insert(k.clone(), v);
        }
    }
    Value::Object(out)
}

pub fn judge_input(
    d: &Decision,
    examples: &[Judgment],
    rows: &[(String, Value)],
    lang: &str,
) -> Value {
    json!({
        "decision": d.name,
        "guide": d.guide,
        "choices": d.choices,
        "language": lang,
        "examples": examples.iter().filter_map(|j| j.chosen.as_ref().map(|c| json!({ "record": compact_row(&j.row), "choice": c }))).collect::<Vec<_>>(),
        "records": rows.iter().map(|(k, r)| json!({ "key": k, "fields": compact_row(r) })).collect::<Vec<_>>(),
    })
}

fn match_choice(s: &str, choices: &[String]) -> Option<String> {
    let s = s.trim();
    choices
        .iter()
        .find(|c| c.as_str() == s)
        .or_else(|| {
            choices
                .iter()
                .find(|c| c.trim().to_lowercase() == s.to_lowercase())
        })
        .cloned()
}

fn confidence(v: &Value) -> f64 {
    let n = v.as_f64().unwrap_or(0.0);
    let n = if n > 0.0 && n <= 1.0 && v.as_f64().is_some_and(|x| x.fract() != 0.0) {
        n * 100.0
    } else {
        n
    };
    n.clamp(0.0, 100.0).round()
}

/// Suggestions by record key. Choices outside the list are dropped; so are keys that were not asked.
pub fn suggestions_from(
    v: &Value,
    choices: &[String],
    keys: &[String],
) -> HashMap<String, Suggest> {
    let mut out = HashMap::new();
    for it in v["items"].as_array().into_iter().flatten() {
        let key = match &it["key"] {
            Value::String(s) => s.trim().to_string(),
            Value::Null => continue,
            other => other.to_string(),
        };
        if !keys.contains(&key) {
            continue;
        }
        let Some(choice) = match_choice(it["choice"].as_str().unwrap_or_default(), choices) else {
            continue;
        };
        let mut alts: Vec<Alt> = it["alts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                match_choice(a["choice"].as_str().unwrap_or_default(), choices).map(|c| Alt {
                    choice: c,
                    confidence: confidence(&a["confidence"]),
                })
            })
            .filter(|a| a.choice != choice)
            .collect();
        alts.dedup_by(|a, b| a.choice == b.choice);
        alts.sort_by(|a, b| {
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        alts.truncate(2);
        out.insert(
            key,
            Suggest {
                choice,
                why: clip(it["why"].as_str().unwrap_or_default(), 200),
                confidence: confidence(&it["confidence"]),
                alts,
            },
        );
    }
    out
}

/// Share of the latest choices that matched the suggestion, in percent, and how many were counted.
pub fn accuracy(decided: &[Judgment]) -> Option<(u32, usize)> {
    let with: Vec<&Judgment> = decided
        .iter()
        .filter(|j| j.suggested.is_some() && j.chosen.is_some())
        .collect();
    if with.is_empty() {
        return None;
    }
    let hit = with
        .iter()
        .filter(|j| j.suggested.as_ref().map(|s| &s.choice) == j.chosen.as_ref())
        .count();
    Some((
        (hit as f64 / with.len() as f64 * 100.0).round() as u32,
        with.len(),
    ))
}

/// `picked` when the person took the suggestion, `fixed` when they chose something else.
pub fn judged_status(j: &Judgment, choice: &str) -> &'static str {
    if j.suggested.as_ref().is_some_and(|s| s.choice == choice) {
        "picked"
    } else {
        "fixed"
    }
}
