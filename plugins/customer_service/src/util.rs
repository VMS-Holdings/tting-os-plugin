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
    let mixed = micros.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (n.wrapping_add(std::process::id() as u64) << 7);
    format!("{:016x}", mixed)
}

pub fn clip(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        t.chars().take(max).collect()
    }
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn trim_decimals(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn group_thousands(v: f64, decimals: usize) -> String {
    let neg = v < 0.0;
    let s = format!("{:.*}", decimals, v.abs());
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i.to_string(), Some(f.to_string())),
        None => (s, None),
    };
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        let f = f.trim_end_matches('0');
        if !f.is_empty() {
            out.push('.');
            out.push_str(f);
        }
    }
    if neg { format!("-{out}") } else { out }
}

/// A value as people read it on a card. When the digits pass 8 the value is shortened:
/// Korean uses 억 and 만 (`12.85억`), other languages use K, M, B, T.
pub fn compact_number(v: f64, lang: &str) -> String {
    if !v.is_finite() {
        return "-".into();
    }
    let a = v.abs();
    let decimals = if a >= 100.0 || a.fract() == 0.0 {
        0
    } else if a >= 1.0 {
        2
    } else {
        4
    };
    let plain = group_thousands(v, decimals);
    let digits = plain.chars().filter(|c| c.is_ascii_digit()).count();
    if digits <= 8 {
        return plain;
    }
    let sign = if v < 0.0 { "-" } else { "" };
    if lang == "ko" {
        let (div, unit) = if a >= 1e12 {
            (1e12, "조")
        } else if a >= 1e8 {
            (1e8, "억")
        } else {
            (1e4, "만")
        };
        return format!("{sign}{}{unit}", trim_decimals(format!("{:.2}", a / div)));
    }
    let (div, unit) = if a >= 1e12 {
        (1e12, "T")
    } else if a >= 1e9 {
        (1e9, "B")
    } else if a >= 1e6 {
        (1e6, "M")
    } else {
        (1e3, "K")
    };
    format!("{sign}{}{unit}", trim_decimals(format!("{:.2}", a / div)))
}

/// Value and unit together: `12.85억원`, `42분`, `8.1%`, `1.29B KRW`.
pub fn format_value(v: f64, unit: &str, lang: &str) -> String {
    let n = compact_number(v, lang);
    let unit = unit.trim();
    if unit.is_empty() {
        n
    } else if lang == "ko" || lang == "ja" || lang == "zh-Hans" || unit == "%" {
        format!("{n}{unit}")
    } else {
        format!("{n} {unit}")
    }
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

/// A signed change in percent with one decimal: `+5.1%`, `-12.3%`, `0%`.
pub fn signed_pct(v: f64) -> String {
    if !v.is_finite() {
        return "-".into();
    }
    let r = (v * 10.0).round() / 10.0;
    if r == 0.0 {
        return "0%".into();
    }
    let s = trim_decimals(format!("{:.1}", r.abs()));
    format!("{}{s}%", if r > 0.0 { "+" } else { "-" })
}

/// A plain number with up to two decimals for multiples such as `3.2`.
pub fn short_number(v: f64) -> String {
    trim_decimals(format!("{:.2}", v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_values_the_same_way() {
        assert_eq!(format_value(1_285_000_000.0, "원", "ko"), "12.85억원");
        assert_eq!(format_value(18_120_000.0, "원", "ko"), "18,120,000원");
        assert_eq!(compact_number(1_290_000_000.0, "en"), "1.29B");
        assert_eq!(format_value(42.0, "min", "en"), "42 min");
        assert_eq!(signed_pct(-12.345), "-12.3%");
        assert_eq!(signed_pct(5.06), "+5.1%");
        assert_eq!(signed_pct(0.01), "0%");
        assert_eq!(short_number(3.0), "3");
        assert_eq!(short_number(2.456), "2.46");
    }
}
