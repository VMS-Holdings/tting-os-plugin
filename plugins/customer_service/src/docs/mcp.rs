//! MCP tools over the indexed documents. The MCP server has no model: the client answers from the numbered passages.
use crate::docs::search;
use crate::docs::store::Store;
use crate::mcp::{content, fail};
use serde_json::{Value, json};

pub fn tools() -> Value {
    json!([
        {
            "name": "customer_service_ask_documents",
            "description": "Finds the paragraphs of the user's documents (vault folders and files added to the tting-task-manager Customer Service plugin) that answer a question. Returns numbered passages with file paths. Answer only from them and cite the numbers like [1]; when there are none, say the documents do not cover it.",
            "inputSchema": { "type": "object", "properties": { "question": { "type": "string" } }, "required": ["question"], "additionalProperties": false }
        },
        {
            "name": "customer_service_search_documents",
            "description": "Full-text search over the paragraphs indexed by the Customer Service plugin. Returns ranked paragraphs with file path and location (heading, page or rows).",
            "inputSchema": {
                "type": "object",
                "properties": { "query": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 50 } },
                "required": ["query"],
                "additionalProperties": false
            }
        }
    ])
}

fn loc(l: &str) -> String {
    if let Some(p) = l.strip_prefix("p:") {
        format!("page {p}")
    } else if let Some(r) = l.strip_prefix("r:") {
        format!("rows {r}")
    } else {
        l.to_string()
    }
}

pub fn call(store: &Store, name: &str, args: &Value) -> Value {
    let scopes: Vec<String> = store
        .scopes()
        .into_iter()
        .filter(|s| s.enabled)
        .map(|s| s.id)
        .collect();
    let (text, limit) = match name {
        "customer_service_ask_documents" => (args["question"].as_str().unwrap_or_default(), 12),
        "customer_service_search_documents" => (
            args["query"].as_str().unwrap_or_default(),
            args["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize,
        ),
        _ => return fail(&format!("unknown tool: {name}")),
    };
    if text.trim().is_empty() {
        return fail("Give a question or query.");
    }
    let (hits, terms) = search::search(store, text, &scopes, limit);
    let results: Vec<Value> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| json!({ "n": i + 1, "source": h.rel, "path": h.path, "where": loc(&h.loc), "text": h.text }))
        .collect();
    if hits.is_empty() {
        return content(
            "No paragraph in the documents matches. Say the documents do not cover it.".into(),
            json!({ "passages": [], "terms": terms }),
        );
    }
    let lines: Vec<String> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let w = loc(&h.loc);
            let w = if w.is_empty() {
                String::new()
            } else {
                format!(" ({w})")
            };
            format!("[{}] {}{w}\n{}", i + 1, h.rel, h.text)
        })
        .collect();
    let head = if name == "customer_service_ask_documents" {
        "Answer only from these passages and cite their numbers like [1]. If they do not answer the question, say so."
    } else {
        "Paragraphs found"
    };
    content(
        format!("{head}\n\n{}", lines.join("\n\n")),
        json!({ "passages": results, "terms": terms }),
    )
}
