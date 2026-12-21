use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 16 hex characters: time in microseconds mixed with a counter, unique inside one process.
pub fn new_id() -> String {
    let micros = Utc::now().timestamp_micros() as u64;
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let mixed = micros.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (n.wrapping_add(std::process::id() as u64) << 7);
    format!("{:016x}", mixed)
}

pub fn clip(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max { t.to_string() } else { t.chars().take(max).collect() }
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// The plugin's own message for `key` (`md.records`) in `lang`, falling back to English, with `{name}` filled.
pub fn message(dir: &Path, lang: &str, key: &str, vars: &[(&str, String)]) -> String {
    let read = |l: &str| -> Option<String> {
        let text = fs::read_to_string(dir.join("locales").join(format!("{l}.json"))).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        let mut cur = &v;
        for part in key.split('.') {
            cur = cur.get(part)?;
        }
        cur.as_str().map(String::from)
    };
    let mut text = read(lang).or_else(|| read("en")).unwrap_or_else(|| key.to_string());
    for (k, v) in vars {
        text = text.replace(&format!("{{{k}}}"), v);
    }
    text
}

/// A file name that is safe on every platform: no separators or control characters, at most 80 characters.
pub fn file_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned = cleaned.trim_matches('.').trim().to_string();
    let cut = clip(&cleaned, 80);
    if cut.is_empty() { "untitled".into() } else { cut }
}

/// `app.capture` arguments: the first line is the task title, the rest its body.
pub fn capture_args(text: &str) -> Value {
    let (title, body) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
    let mut args = json!({ "title": title.trim() });
    if !body.trim().is_empty() {
        args["body"] = json!(body.trim());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("환불은 언제/들어오나요?"), "환불은 언제 들어오나요");
        assert_eq!(file_name("..."), "untitled");
        assert_eq!(file_name("a:b*c"), "a b c");
    }
}
