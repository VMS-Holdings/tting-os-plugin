//! AI properties: the prompt, the answer schema and how answers are checked. The model fills one value per record.
use crate::data::model::AiProperty;
use crate::util::clip;
use serde_json::{Value, json};

pub const BATCH: usize = 20;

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

pub fn system_prompt(p: &AiProperty, lang: &str) -> String {
    let task = match p.kind.as_str() {
        "classify" => {
            let rules: Vec<String> = p
                .categories
                .iter()
                .map(|c| {
                    if c.rule.trim().is_empty() {
                        format!("- {}", c.value)
                    } else {
                        format!("- {}: {}", c.value, c.rule.trim())
                    }
                })
                .collect();
            format!(
                "Pick exactly one category for each record. Categories and their criteria:\n{}",
                rules.join("\n")
            )
        }
        "sentiment" => {
            "Judge the customer's sentiment in each record: positive, neutral or negative."
                .to_string()
        }
        "yesno" => "Answer yes or no for each record.".to_string(),
        "summary" => format!(
            "Summarize each record in one or two short sentences in {}.",
            language_name(lang)
        ),
        "translate" => format!(
            "Translate each record into {}. Keep names, numbers and codes as they are.",
            language_name(p.target_lang.as_deref().unwrap_or(lang))
        ),
        _ => String::new(),
    };
    let mut s = format!(
        "You fill the field \"{}\" for business records. Each record has a key and input text.\n{task}\n",
        p.name
    );
    if !p.prompt.trim().is_empty() {
        s.push_str(&format!(
            "\nInstructions from the user:\n{}\n",
            p.prompt.trim()
        ));
    }
    s.push_str(
        "\nReturn one result per record with the same key. confidence is between 0 and 1: how sure you are. \
Use only the input text. Never invent facts.",
    );
    s
}

pub fn schema(p: &AiProperty) -> Value {
    let allowed = p.allowed();
    let value = if allowed.is_empty() {
        json!({ "type": "string" })
    } else {
        json!({ "type": "string", "enum": allowed })
    };
    json!({
        "type": "object",
        "properties": {
            "results": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": { "key": { "type": "string" }, "value": value, "confidence": { "type": "number" } },
                    "required": ["key", "value", "confidence"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["results"],
        "additionalProperties": false
    })
}

/// The model input: earlier corrections as examples, then the records.
pub fn input(rows: &[(String, String)], examples: &[(String, String)]) -> Value {
    json!({
        "examples": examples.iter().map(|(i, v)| json!({ "input": clip(i, 800), "value": v })).collect::<Vec<_>>(),
        "records": rows.iter().map(|(k, i)| json!({ "key": k, "input": i })).collect::<Vec<_>>(),
    })
}

/// Keeps answers for keys that were asked, with an allowed value. Free text is clipped.
pub fn parse(
    p: &AiProperty,
    rows: &[(String, String)],
    value: &Value,
) -> Vec<(String, String, f64)> {
    let allowed = p.allowed();
    let asked: std::collections::HashSet<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    value["results"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            let key = r["key"].as_str()?;
            if !asked.contains(key) {
                return None;
            }
            let v = r["value"].as_str()?.trim();
            let v = if allowed.is_empty() {
                clip(v, 2000)
            } else {
                allowed.iter().find(|a| a.eq_ignore_ascii_case(v))?.clone()
            };
            if v.is_empty() {
                return None;
            }
            let c = r["confidence"].as_f64().unwrap_or(0.5).clamp(0.0, 1.0);
            Some((key.to_string(), v, c))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::model::Category;

    fn voc() -> AiProperty {
        AiProperty {
            name: "VOC".into(),
            kind: "classify".into(),
            categories: vec![
                Category {
                    value: "refund".into(),
                    rule: "asks for money back".into(),
                },
                Category {
                    value: "other".into(),
                    rule: String::new(),
                },
            ],
            prompt: "Pick what the customer asked first.".into(),
            ..Default::default()
        }
    }

    #[test]
    fn prompt_lists_criteria_and_user_instructions() {
        let s = system_prompt(&voc(), "ko");
        assert!(
            s.contains("- refund: asks for money back")
                && s.contains("- other")
                && s.contains("Pick what the customer asked first.")
        );
        assert_eq!(
            schema(&voc())["properties"]["results"]["items"]["properties"]["value"]["enum"],
            json!(["refund", "other"])
        );
        let t = AiProperty {
            kind: "translate".into(),
            target_lang: Some("ja".into()),
            ..Default::default()
        };
        assert!(system_prompt(&t, "ko").contains("Japanese"));
    }

    #[test]
    fn drops_unknown_keys_and_values() {
        let rows = vec![
            ("Q1".to_string(), "x".to_string()),
            ("Q2".to_string(), "y".to_string()),
        ];
        let v = json!({ "results": [
            { "key": "Q1", "value": "Refund", "confidence": 0.9 },
            { "key": "Q2", "value": "bogus", "confidence": 0.9 },
            { "key": "Q9", "value": "refund", "confidence": 0.9 },
            { "key": "Q2", "value": "other", "confidence": 7 }
        ] });
        assert_eq!(
            parse(&voc(), &rows, &v),
            vec![
                ("Q1".into(), "refund".into(), 0.9),
                ("Q2".into(), "other".into(), 1.0)
            ]
        );
    }
}
