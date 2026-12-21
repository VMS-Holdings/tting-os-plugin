use crate::util::clip;
use serde_json::Value;
use std::fs;
use std::path::Path;

/// The plugin's own message for `key` (`md.records`) in `lang`, falling back to English, with `{name}` filled.
pub fn message(dir: &Path, lang: &str, key: &str, vars: &[(&str, String)]) -> String {
    let read = |l: &str| -> Option<String> {
        let text = fs::read_to_string(dir.join("locales").join(format!("{l}.json"))).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        let mut cur = &v["docs"];
        for part in key.split('.') {
            cur = cur.get(part)?;
        }
        cur.as_str().map(String::from)
    };
    let mut text = read(lang)
        .or_else(|| read("en"))
        .unwrap_or_else(|| key.to_string());
    for (k, v) in vars {
        text = text.replace(&format!("{{{k}}}"), v);
    }
    text
}

/// A file name that is safe on every platform: no separators or control characters, at most 80 characters.
pub fn file_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned = cleaned.trim_matches('.').trim().to_string();
    let cut = clip(&cleaned, 80);
    if cut.is_empty() {
        "untitled".into()
    } else {
        cut
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_safe() {
        assert_eq!(
            file_name("환불은 언제/들어오나요?"),
            "환불은 언제 들어오나요"
        );
        assert_eq!(file_name("..."), "untitled");
        assert_eq!(file_name("a:b*c"), "a b c");
    }
}
