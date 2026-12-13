use crate::host::Host;
use crate::scene::KINDS;
use crate::store::{Diagram, DiagramItem, Scene};
use crate::text::clip;
use serde_json::{Value, json};
use std::time::Duration;

pub struct Draft {
    pub title: String,
    pub summary: Vec<String>,
    pub article: String,
    pub scenes: Vec<Scene>,
}

pub fn language_name(lang: &str) -> &'static str {
    match lang {
        "ja" => "Japanese",
        "zh-Hans" => "Simplified Chinese",
        "ko" => "Korean",
        "es" => "Spanish",
        "fr" => "French",
        "pt-BR" => "Brazilian Portuguese",
        _ => "English",
    }
}

fn budget(lang: &str) -> &'static str {
    match lang {
        "ko" => "300 Korean characters",
        "ja" => "320 Japanese characters",
        "zh-Hans" => "240 Chinese characters",
        "es" | "fr" | "pt-BR" => "130 words",
        _ => "140 words",
    }
}

pub fn system_prompt(lang: &str) -> String {
    format!(
        "You turn ONE blog post into a vertical short video (at most 60 seconds) and a rewritten article, both in {language}.\n\
Use only what the post says. Never invent numbers, names, quotes, dates or claims. Translate when the post is in another language.\n\n\
Return:\n\
- title: a clear title in {language}.\n\
- summary: exactly three one-line takeaways.\n\
- article: the post rewritten faithfully as Markdown (short paragraphs, headings, lists; keep code blocks as they are). No links or images that are not in the post.\n\
- scenes: 5 to 8 scenes. All narration together must stay under {budget}. Scene 1 has kind \"title\": heading = the hook, items[0].detail = one supporting line. The last scene states the main takeaway.\n\n\
Each scene has one diagram that shows the idea of its narration:\n\
- list: 2-5 points (label, detail)\n\
- flow: 2-5 steps of a process, in order (label, detail)\n\
- compare: two sides; set left and right headers, give 2-4 items per side with side = \"left\" or \"right\"\n\
- stat: items[0].value is a number that appears in the post (\"42%\", \"3x\", \"1.2M\") with label and detail; up to two more stats\n\
- timeline: 2-5 ordered events; value = date or step\n\
- cycle: 3-5 stages that repeat (label only, very short)\n\
- quote: items[0].detail = a sentence from the post, items[0].label = who said it if known\n\
Prefer flow, compare, timeline, cycle or stat whenever the post has a process, a contrast, a history, a loop or a real number.\n\n\
Lengths: heading under 40 characters, label under 28, detail under 60. For Chinese, Japanese and Korean use half of these.\n\
Narration is spoken: natural sentences, no Markdown, no emoji, no URLs, numbers written as they are said.",
        language = language_name(lang),
        budget = budget(lang),
    )
}

pub fn schema() -> Value {
    let item = json!({
        "type": "object",
        "properties": {
            "label": { "type": "string" },
            "detail": { "type": "string" },
            "value": { "type": "string" },
            "side": { "type": "string", "enum": ["left", "right", ""] }
        },
        "required": ["label", "detail", "value", "side"],
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "summary": { "type": "array", "items": { "type": "string" } },
            "article": { "type": "string" },
            "scenes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "narration": { "type": "string" },
                        "diagram": {
                            "type": "object",
                            "properties": {
                                "kind": { "type": "string", "enum": KINDS },
                                "heading": { "type": "string" },
                                "left": { "type": "string" },
                                "right": { "type": "string" },
                                "items": { "type": "array", "items": item }
                            },
                            "required": ["kind", "heading", "left", "right", "items"],
                            "additionalProperties": false
                        }
                    },
                    "required": ["narration", "diagram"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["title", "summary", "article", "scenes"],
        "additionalProperties": false
    })
}

fn s(v: &Value, max: usize) -> String {
    clip(v.as_str().unwrap_or_default(), max)
}

pub fn parse(value: &Value) -> Result<Draft, String> {
    let scenes: Vec<Scene> = value["scenes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|sc| {
            let narration = s(&sc["narration"], 600);
            if narration.is_empty() {
                return None;
            }
            let d = &sc["diagram"];
            let kind = d["kind"]
                .as_str()
                .filter(|k| KINDS.contains(k))
                .unwrap_or("list")
                .to_string();
            let items = d["items"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .take(if kind == "compare" { 8 } else { 5 })
                .map(|i| DiagramItem {
                    label: s(&i["label"], 60),
                    detail: s(&i["detail"], 200),
                    value: s(&i["value"], 16),
                    side: s(&i["side"], 5),
                })
                .collect();
            Some(Scene {
                narration,
                diagram: Diagram {
                    kind,
                    heading: s(&d["heading"], 80),
                    left: s(&d["left"], 30),
                    right: s(&d["right"], 30),
                    items,
                },
                duration_ms: 0,
            })
        })
        .take(8)
        .collect();
    let title = s(&value["title"], 160);
    if title.is_empty() || scenes.len() < 3 {
        return Err("error.model".into());
    }
    Ok(Draft {
        title,
        summary: value["summary"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|v| s(v, 200))
            .filter(|v| !v.is_empty())
            .take(3)
            .collect(),
        article: value["article"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string(),
        scenes,
    })
}

pub fn generate(host: &Host, model: &str, lang: &str, input: Value) -> Result<Draft, String> {
    let mut params = json!({ "system": system_prompt(lang), "input": input.to_string(), "schema": schema(), "timeout_s": 300 });
    if model.is_empty() || model == "auto" {
        params["role"] = json!("batch");
    } else {
        params["model"] = json!(model);
    }
    let reply = host.ask("host.model_json", params, Duration::from_secs(330))?;
    parse(&reply["value"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_cleans_model_output() {
        let v = json!({
            "title": "T", "summary": ["a", "b", "c", "d"], "article": " body ",
            "scenes": [
                { "narration": "one", "diagram": { "kind": "title", "heading": "h", "left": "", "right": "", "items": [] } },
                { "narration": "two", "diagram": { "kind": "bogus", "heading": "h", "left": "", "right": "", "items": [{ "label": "x", "detail": "", "value": "", "side": "" }] } },
                { "narration": "", "diagram": { "kind": "list", "heading": "skipped", "left": "", "right": "", "items": [] } },
                { "narration": "three", "diagram": { "kind": "stat", "heading": "h", "left": "", "right": "", "items": [] } }
            ]
        });
        let d = parse(&v).unwrap();
        assert_eq!(d.summary.len(), 3);
        assert_eq!(d.article, "body");
        assert_eq!(d.scenes.len(), 3);
        assert_eq!(d.scenes[1].diagram.kind, "list");
        assert!(parse(&json!({ "title": "T", "scenes": [] })).is_err());
        assert!(
            system_prompt("ko").contains("Korean")
                && system_prompt("ko").contains("300 Korean characters")
        );
    }
}
