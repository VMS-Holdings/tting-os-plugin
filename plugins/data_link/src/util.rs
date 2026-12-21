use chrono::{NaiveDate, NaiveDateTime, SecondsFormat, Utc};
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

pub fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A SQL identifier in double quotes, with inner quotes doubled. Same rule in SQLite and Postgres.
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('\0', "").replace('"', "\"\""))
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

/// Parses a number written the way spreadsheets export it: `1,234.5`, ` 12 `, `-3`, `45%` (as 45).
pub fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim().trim_end_matches('%').replace(',', "");
    if t.is_empty() || t == "-" || t.starts_with('+') && t.len() == 1 {
        return None;
    }
    let t = t.strip_prefix('+').unwrap_or(&t);
    if t.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E') {
        t.parse::<f64>().ok().filter(|v| v.is_finite())
    } else {
        None
    }
}

/// Normalizes a date or date-time to `YYYY-MM-DD` or `YYYY-MM-DD HH:MM:SS`, which sort and compare as text.
pub fn parse_date(s: &str) -> Option<String> {
    let t = s.trim();
    if t.len() < 8 || t.len() > 40 {
        return None;
    }
    let t = t.replace(['/', '.'], "-");
    let t = t.trim_end_matches('-');
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(t) {
        return Some(d.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string());
    }
    let t = t.trim_end_matches('Z');
    for f in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d- %H:%M:%S",
        "%Y-%m-%d- %H:%M",
    ] {
        if let Ok(d) = NaiveDateTime::parse_from_str(t, f) {
            return Some(d.format("%Y-%m-%d %H:%M:%S").to_string());
        }
    }
    for f in ["%Y-%m-%d", "%Y-%m-%d-"] {
        if let Ok(d) = NaiveDate::parse_from_str(t, f) {
            return Some(d.format("%Y-%m-%d").to_string());
        }
    }
    None
}

/// The day after a `YYYY-MM-DD` date, for an exclusive upper bound.
pub fn next_day(date: &str) -> Option<String> {
    let d = NaiveDate::parse_from_str(date.get(..10)?, "%Y-%m-%d").ok()?;
    Some(d.succ_opt()?.format("%Y-%m-%d").to_string())
}

fn trim_decimals(s: String) -> String {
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
    let decimals = if a >= 100.0 || a.fract() == 0.0 { 0 } else if a >= 1.0 { 2 } else { 4 };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_values_past_eight_digits() {
        assert_eq!(compact_number(1_285_000_000.0, "ko"), "12.85억");
        assert_eq!(format_value(1_285_000_000.0, "원", "ko"), "12.85억원");
        assert_eq!(compact_number(12_345_678.0, "ko"), "12,345,678");
        assert_eq!(compact_number(123_456_789.0, "ko"), "1.23억");
        assert_eq!(compact_number(99_999_999.0, "ko"), "99,999,999");
        assert_eq!(compact_number(1_234_567.891, "ko"), "1,234,568");
        assert_eq!(compact_number(-300_000_000.0, "ko"), "-3억");
        assert_eq!(compact_number(2_500_000_000_000.0, "ko"), "2.5조");
        assert_eq!(compact_number(1_290_000_000.0, "en"), "1.29B");
        assert_eq!(compact_number(42.0, "en"), "42");
        assert_eq!(compact_number(8.126, "ko"), "8.13");
        assert_eq!(format_value(8.1, "%", "en"), "8.1%");
        assert_eq!(format_value(42.0, "min", "en"), "42 min");
    }

    #[test]
    fn reads_numbers_and_dates_from_exports() {
        assert_eq!(parse_number("1,234.5"), Some(1234.5));
        assert_eq!(parse_number("45%"), Some(45.0));
        assert_eq!(parse_number("C-20931"), None);
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_date("2026/12/21 10:31").as_deref(), Some("2026-12-21 10:31:00"));
        assert_eq!(parse_date("2026-12-21").as_deref(), Some("2026-12-21"));
        assert_eq!(parse_date("2026.12.21.").as_deref(), Some("2026-12-21"));
        assert_eq!(parse_date("2026-12-21T01:00:00Z").as_deref(), Some("2026-12-21 01:00:00"));
        assert_eq!(parse_date("Q-184021"), None);
        assert_eq!(next_day("2026-12-31").as_deref(), Some("2027-01-01"));
        assert_eq!(ident("a\"b"), "\"a\"\"b\"");
    }
}
