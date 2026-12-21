//! The plugin's own strings for text the server writes: CSV headers, answers and MCP summaries.
use serde_json::Value;
use std::path::Path;

pub struct Messages(Value);

impl Messages {
    pub fn load(dir: &Path, lang: &str) -> Self {
        let read = |l: &str| {
            std::fs::read_to_string(dir.join("locales").join(format!("{l}.json")))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .map(|v| v["board"].clone())
        };
        Messages(read(lang).or_else(|| read("en")).unwrap_or(Value::Null))
    }

    #[cfg(test)]
    pub fn from(v: Value) -> Self {
        Messages(v)
    }

    /// The message with `{name}` placeholders filled. Missing keys come back as the key.
    pub fn t(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut s = self
            .0
            .pointer(&format!("/{}", key.replace('.', "/")))
            .and_then(Value::as_str)
            .unwrap_or(key)
            .to_string();
        for (k, v) in vars {
            s = s.replace(&format!("{{{k}}}"), v);
        }
        s
    }
}

/// `+8.2%`, `-1.8%p` (`pp` outside Korean), `0.0`.
pub fn delta_text(d: f64, kind: &str, lang: &str) -> String {
    let sign = if d > 0.0 {
        "+"
    } else if d < 0.0 {
        "-"
    } else {
        ""
    };
    let a = d.abs();
    let n = if a >= 100.0 {
        format!("{a:.0}")
    } else {
        format!("{a:.1}")
    };
    match kind {
        "pp" if lang == "ko" => format!("{sign}{n}%p"),
        "pp" => format!("{sign}{n} pp"),
        _ => format!("{sign}{n}%"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fills_placeholders_and_writes_changes() {
        let m = Messages::from(json!({ "ask": { "answer": "{metric}: {value}" } }));
        assert_eq!(
            m.t("ask.answer", &[("metric", "문의 수"), ("value", "1,284건")]),
            "문의 수: 1,284건"
        );
        assert_eq!(m.t("missing.key", &[]), "missing.key");
        assert_eq!(delta_text(8.24, "pct", "ko"), "+8.2%");
        assert_eq!(delta_text(-1.8, "pp", "ko"), "-1.8%p");
        assert_eq!(delta_text(0.9, "pp", "en"), "+0.9 pp");
        assert_eq!(delta_text(-100.0, "pct", "en"), "-100%");
    }
}
