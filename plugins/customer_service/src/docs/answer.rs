//! Prompts and result handling for answers with numbered citations, and for FAQ and reply scripts.
use crate::docs::model::{Cite, Hit, Sentence, Step};
use crate::util::clip;
use serde_json::{Value, json};

fn lang_name(lang: &str) -> &'static str {
    match lang {
        "ko" => "Korean",
        "ja" => "Japanese",
        "zh-Hans" => "Simplified Chinese",
        "es" => "Spanish",
        "fr" => "French",
        "pt-BR" => "Brazilian Portuguese",
        _ => "English",
    }
}

/// Numbered passages as the model sees them.
pub fn passages(hits: &[Cite]) -> Value {
    json!(hits.iter().map(|c| json!({ "n": c.n, "source": c.rel, "where": c.loc, "text": clip(&c.text, 1400) })).collect::<Vec<_>>())
}

pub fn cite_of(n: usize, h: &Hit) -> Cite {
    Cite {
        n,
        kind: if h.doc < 0 {
            "memory".into()
        } else {
            "doc".into()
        },
        rel: h.rel.clone(),
        path: h.path.clone(),
        loc: h.loc.clone(),
        text: h.text.clone(),
    }
}

pub fn ask_system(lang: &str) -> String {
    format!(
        "You answer questions from company documents. Use only the numbered passages you are given. \
         Write in {} with short, plain sentences, the way a support lead would explain it. \
         After each sentence list the numbers of the passages that support it in `cites`. \
         Every sentence must have at least one citation. Do not add facts, numbers or rules that are not in the passages. \
         When they answer only part of the question, answer that part and write nothing about the rest: a sentence about what is missing has no passage to cite. \
         When the passages do not answer the question, set found to false and leave paragraphs empty.",
        lang_name(lang)
    )
}

pub fn ask_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "found": { "type": "boolean" },
            "paragraphs": { "type": "array", "items": {
                "type": "object",
                "properties": { "sentences": { "type": "array", "items": {
                    "type": "object",
                    "properties": { "text": { "type": "string" }, "cites": { "type": "array", "items": { "type": "integer" } } },
                    "required": ["text", "cites"], "additionalProperties": false
                } } },
                "required": ["sentences"], "additionalProperties": false
            } }
        },
        "required": ["found", "paragraphs"],
        "additionalProperties": false
    })
}

/// Model citations renumbered 1, 2, 3 in the order they first appear; numbers outside the passages are dropped,
/// and sentences left without a citation are dropped too. Returns the paragraphs and the cited passages.
pub fn renumber(paragraphs: &[Vec<Sentence>], given: &[Cite]) -> (Vec<Vec<Sentence>>, Vec<Cite>) {
    let mut order: Vec<usize> = vec![];
    let mut out = vec![];
    for para in paragraphs {
        let mut sentences = vec![];
        for s in para {
            let mut cites = vec![];
            for n in &s.cites {
                if !given.iter().any(|c| c.n == *n) {
                    continue;
                }
                let pos = match order.iter().position(|o| o == n) {
                    Some(p) => p,
                    None => {
                        order.push(*n);
                        order.len() - 1
                    }
                };
                if !cites.contains(&(pos + 1)) {
                    cites.push(pos + 1);
                }
            }
            let text = s.text.trim().to_string();
            if !cites.is_empty() && !text.is_empty() {
                sentences.push(Sentence { text, cites });
            }
        }
        if !sentences.is_empty() {
            out.push(sentences);
        }
    }
    let cites = order
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            given.iter().find(|c| c.n == *n).map(|c| Cite {
                n: i + 1,
                ..c.clone()
            })
        })
        .collect();
    (out, cites)
}

pub fn parse_paragraphs(v: &Value) -> Vec<Vec<Sentence>> {
    v["paragraphs"]
        .as_array()
        .map(|ps| {
            ps.iter()
                .map(|p| {
                    serde_json::from_value::<Vec<Sentence>>(p["sentences"].clone())
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default()
}

// ---------- FAQ and reply scripts ----------

pub fn group_system(lang: &str, faq: bool, script: bool) -> String {
    let want = match (faq, script) {
        (true, true) => {
            "up to 8 frequently asked questions (kind faq) and up to 4 situations that need a reply script (kind script)"
        }
        (false, true) => "up to 6 situations that need a reply script (kind script)",
        _ => "up to 8 frequently asked questions (kind faq)",
    };
    format!(
        "You read customer records (for example support inquiries) and find what people ask most. \
         Return {want}, most frequent first. Each item has a title written in {} as the customer would ask it \
         (for a script, a short name of the situation), the numbers of the records it covers in `records`, \
         and `query`: 3 to 8 words in {} to search the policy documents for the answer. \
         Only make an item when at least 2 records ask the same thing.",
        lang_name(lang),
        lang_name(lang)
    )
}

pub fn group_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "items": { "type": "array", "items": {
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": ["faq", "script"] },
                "title": { "type": "string" },
                "records": { "type": "array", "items": { "type": "integer" } },
                "query": { "type": "string" }
            },
            "required": ["kind", "title", "records", "query"], "additionalProperties": false
        } } },
        "required": ["items"], "additionalProperties": false
    })
}

pub fn write_system(lang: &str) -> String {
    format!(
        "You write support answers from policy passages. Each item comes with its own numbered passages. \
         Write in {} in short, polite sentences that an agent can send as they are. \
         For kind faq fill `answer` with 1 to 3 sentences. For kind script fill `steps` with 2 to 4 steps, \
         each with a `label` of one to three words in the same language (what the step does: a first reply, a check, an offer) and the `text` to say. \
         List the passage numbers that support each sentence or step in `cites`. Every FAQ sentence and every script step \
         that states a rule, time or amount needs at least one; a greeting step may have none. \
         Use only facts from the item's passages. When they do not answer the item, set found to false.",
        lang_name(lang)
    )
}

pub fn write_schema() -> Value {
    let cites = json!({ "type": "array", "items": { "type": "integer" } });
    json!({
        "type": "object",
        "properties": { "items": { "type": "array", "items": {
            "type": "object",
            "properties": {
                "index": { "type": "integer" },
                "found": { "type": "boolean" },
                "answer": { "type": "array", "items": {
                    "type": "object", "properties": { "text": { "type": "string" }, "cites": cites },
                    "required": ["text", "cites"], "additionalProperties": false } },
                "steps": { "type": "array", "items": {
                    "type": "object", "properties": { "label": { "type": "string" }, "text": { "type": "string" }, "cites": cites },
                    "required": ["label", "text", "cites"], "additionalProperties": false } }
            },
            "required": ["index", "found", "answer", "steps"], "additionalProperties": false
        } } },
        "required": ["items"], "additionalProperties": false
    })
}

/// Script steps renumbered the same way as answers. A step without a citation (a greeting) stays, but a script
/// with no cited step at all is empty.
pub fn renumber_steps(steps: &[Step], given: &[Cite]) -> (Vec<Step>, Vec<Cite>) {
    let mut order: Vec<usize> = vec![];
    for st in steps {
        for n in &st.cites {
            if given.iter().any(|c| c.n == *n) && !order.contains(n) {
                order.push(*n);
            }
        }
    }
    let cites: Vec<Cite> = order
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            given.iter().find(|c| c.n == *n).map(|c| Cite {
                n: i + 1,
                ..c.clone()
            })
        })
        .collect();
    let kept: Vec<Step> = steps
        .iter()
        .filter(|st| !st.text.trim().is_empty())
        .map(|st| {
            let mut c: Vec<usize> = vec![];
            for p in st
                .cites
                .iter()
                .filter_map(|n| order.iter().position(|o| o == n))
            {
                if !c.contains(&(p + 1)) {
                    c.push(p + 1);
                }
            }
            Step {
                label: st.label.trim().to_string(),
                text: st.text.trim().to_string(),
                cites: c,
            }
        })
        .collect();
    if cites.is_empty() {
        (vec![], vec![])
    } else {
        (kept, cites)
    }
}

/// Text with `[1]` markers as people edit it, back to sentences: each marker group closes a sentence.
pub fn parse_marked(text: &str, max: usize) -> Vec<Sentence> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut cites: Vec<usize> = vec![];
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            let close = chars[i..].iter().position(|c| *c == ']').map(|p| i + p);
            if let Some(end) = close {
                let inner: String = chars[i + 1..end].iter().collect();
                if let Ok(n) = inner.trim().parse::<usize>() {
                    if n >= 1 && n <= max && !cites.contains(&n) {
                        cites.push(n);
                    }
                    i = end + 1;
                    let more = chars[i..].iter().take_while(|c| c.is_whitespace()).count();
                    if chars.get(i + more) != Some(&'[') {
                        while i < chars.len() && ".!?。！？,".contains(chars[i]) {
                            cur.push(chars[i]);
                            i += 1;
                        }
                        let t = cur.trim().to_string();
                        if !t.is_empty() {
                            out.push(Sentence {
                                text: t,
                                cites: std::mem::take(&mut cites),
                            });
                        }
                        cur.clear();
                    }
                    continue;
                }
            }
        }
        cur.push(chars[i]);
        i += 1;
    }
    let t = cur.trim().to_string();
    if !t.is_empty() {
        out.push(Sentence { text: t, cites });
    }
    out
}

pub fn marked(sentences: &[Sentence]) -> String {
    sentences
        .iter()
        .map(|s| {
            format!(
                "{}{}",
                s.text,
                s.cites.iter().map(|n| format!("[{n}]")).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cite(n: usize) -> Cite {
        Cite {
            n,
            kind: "doc".into(),
            rel: format!("v/{n}.md"),
            path: String::new(),
            loc: String::new(),
            text: format!("p{n}"),
        }
    }

    #[test]
    fn citations_are_renumbered_in_reading_order() {
        let given: Vec<Cite> = (1..=12).map(cite).collect();
        let paras = vec![
            vec![
                Sentence {
                    text: "a".into(),
                    cites: vec![7],
                },
                Sentence {
                    text: "b".into(),
                    cites: vec![3, 7, 99],
                },
            ],
            vec![
                Sentence {
                    text: "c".into(),
                    cites: vec![],
                },
                Sentence {
                    text: "d".into(),
                    cites: vec![5],
                },
            ],
        ];
        let (out, cites) = renumber(&paras, &given);
        assert_eq!(out[0][0].cites, vec![1]);
        assert_eq!(out[0][1].cites, vec![2, 1]);
        assert_eq!(out[1].len(), 1, "sentence without a citation is dropped");
        assert_eq!(out[1][0].cites, vec![3]);
        assert_eq!(
            cites.iter().map(|c| c.rel.as_str()).collect::<Vec<_>>(),
            ["v/7.md", "v/3.md", "v/5.md"]
        );
        assert_eq!(cites.iter().map(|c| c.n).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn steps_keep_labels() {
        let given: Vec<Cite> = (1..=3).map(cite).collect();
        let steps = vec![
            Step {
                label: "첫 응답".into(),
                text: "죄송해요.".into(),
                cites: vec![2],
            },
            Step {
                label: "근거 없음".into(),
                text: "x".into(),
                cites: vec![],
            },
            Step {
                label: "안내".into(),
                text: "3영업일".into(),
                cites: vec![1, 2],
            },
        ];
        let (kept, cites) = renumber_steps(&steps, &given);
        assert_eq!(kept.len(), 3, "a step without a citation stays");
        assert_eq!(kept[0].cites, vec![1]);
        assert_eq!(kept[1].cites, Vec::<usize>::new());
        assert_eq!(kept[2].label, "안내");
        assert_eq!(kept[2].cites, vec![2, 1]);
        assert_eq!(cites.len(), 2);
        let none = vec![Step {
            label: "a".into(),
            text: "b".into(),
            cites: vec![],
        }];
        assert!(renumber_steps(&none, &given).0.is_empty());
    }

    #[test]
    fn edited_text_keeps_markers() {
        let s = parse_marked(
            "상품 불량이면 회사가 내요[1][2]. 30일 안에 접수해 주세요 [2] 끝",
            2,
        );
        assert_eq!(s.len(), 3);
        assert_eq!(
            s[0],
            Sentence {
                text: "상품 불량이면 회사가 내요.".into(),
                cites: vec![1, 2]
            }
        );
        assert_eq!(s[1].text, "30일 안에 접수해 주세요");
        assert_eq!(
            s[2],
            Sentence {
                text: "끝".into(),
                cites: vec![]
            }
        );
        assert_eq!(parse_marked("a [9] b", 2)[0].cites, Vec::<usize>::new());
        assert_eq!(
            marked(&[Sentence {
                text: "가".into(),
                cites: vec![1, 2]
            }]),
            "가[1][2]"
        );
    }
}
