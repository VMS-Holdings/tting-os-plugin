//! Times as the CX tables keep them (local wall clock, `YYYY-MM-DDTHH:MM:SS`), CSV cells and masking.
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};

pub const FMT: &str = "%Y-%m-%dT%H:%M:%S";

pub fn fmt(t: NaiveDateTime) -> String {
    t.format(FMT).to_string()
}

pub fn now_local() -> NaiveDateTime {
    Local::now().naive_local()
}

/// Any common time text to local wall clock: RFC 3339 with an offset (converted), naive date-times
/// with `T` or a space, dates, and Unix seconds or milliseconds.
pub fn norm(s: &str) -> Option<String> {
    parse(s).map(fmt)
}

pub fn parse(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Local).naive_local());
    }
    if let Ok(t) = DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z") {
        return Some(t.with_timezone(&Local).naive_local());
    }
    for f in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
        "%Y.%m.%d %H:%M:%S",
        "%Y.%m.%d %H:%M",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, f) {
            return Some(t);
        }
    }
    for f in ["%Y-%m-%d", "%Y/%m/%d", "%Y.%m.%d"] {
        if let Ok(d) = NaiveDate::parse_from_str(s, f) {
            return d.and_hms_opt(0, 0, 0);
        }
    }
    if let Ok(n) = s.parse::<i64>() {
        return from_unix(n);
    }
    None
}

/// Unix seconds, or milliseconds when the number is that large.
pub fn from_unix(n: i64) -> Option<NaiveDateTime> {
    let secs = if n > 100_000_000_000 { n / 1000 } else { n };
    Utc.timestamp_opt(secs, 0)
        .single()
        .map(|t| t.with_timezone(&Local).naive_local())
}

pub fn to_unix(t: NaiveDateTime) -> i64 {
    Local
        .from_local_datetime(&t)
        .earliest()
        .map(|t| t.timestamp())
        .unwrap_or_else(|| t.and_utc().timestamp())
}

/// RFC 3339 in UTC, for `updated_since` style parameters.
pub fn to_utc_text(t: NaiveDateTime) -> String {
    DateTime::<Utc>::from_timestamp(to_unix(t), 0)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

pub fn minutes(a: &str, b: &str) -> Option<f64> {
    let (a, b) = (parse(a)?, parse(b)?);
    Some((b - a).num_seconds() as f64 / 60.0)
}

/// `김하늘` → `김*늘`, `kim@shop.kr` → `k**@shop.kr`, `010-1234-5678` → `010-****-5678`.
pub fn mask_name(s: &str) -> String {
    let c: Vec<char> = s.trim().chars().collect();
    match c.len() {
        0 => String::new(),
        1 => "*".into(),
        2 => format!("{}*", c[0]),
        n => format!("{}{}{}", c[0], "*".repeat(n - 2), c[n - 1]),
    }
}

pub fn mask_email(s: &str) -> String {
    match s.trim().split_once('@') {
        Some((user, host)) => {
            let first: String = user.chars().take(1).collect();
            format!(
                "{first}{}@{host}",
                "*".repeat(user.chars().count().saturating_sub(1).max(2))
            )
        }
        None => mask_name(s),
    }
}

pub fn mask_phone(s: &str) -> String {
    let digits: Vec<(usize, char)> = s
        .char_indices()
        .filter(|(_, c)| c.is_ascii_digit())
        .collect();
    if digits.len() < 7 {
        return "*".repeat(s.chars().count());
    }
    let keep_head = 3;
    let keep_tail = 4;
    let hide: std::collections::HashSet<usize> = digits[keep_head..digits.len() - keep_tail]
        .iter()
        .map(|(i, _)| *i)
        .collect();
    s.char_indices()
        .map(|(i, c)| if hide.contains(&i) { '*' } else { c })
        .collect()
}

/// Whether a run of digits and marks may name a person or an account: phone, resident, card and account numbers.
/// Only an order number is left as it is: nine digits or more in one piece that are none of those.
fn personal(run: &str) -> bool {
    let d: Vec<u32> = run.chars().filter_map(|c| c.to_digit(10)).collect();
    if d.len() < 9 {
        return false;
    }
    if d.len() != run.chars().count() {
        return true;
    }
    let two = |i: usize| d[i] * 10 + d[i + 1];
    let phone = d.len() <= 13 && (d[0] == 0 || d[0] == 8 && d[1] == 2);
    let resident = d.len() == 13 && (1..=12).contains(&two(2)) && (1..=31).contains(&two(4));
    phone || resident || d.len() == 15 || d.len() == 16
}

/// Hides the personal numbers of one word, whatever is written right before or after them.
fn mask_numbers(w: &str) -> String {
    let mark = |c: char| "-+().".contains(c);
    let part = |c: char| c.is_ascii_digit() || mark(c);
    let mut out = String::new();
    let mut rest = w;
    while let Some(i) = rest.find(part) {
        out.push_str(&rest[..i]);
        let end = rest[i..].find(|c| !part(c)).map_or(rest.len(), |n| i + n);
        let run = &rest[i..end];
        // A full stop or bracket around an order number is not part of it. A leading plus is a phone number.
        let core = run.trim_matches(|c| mark(c) && c != '+');
        if personal(core) {
            out.push_str(&mask_phone(run));
        } else {
            out.push_str(run);
        }
        rest = &rest[end..];
    }
    out + rest
}

/// Contact details inside free text: emails, phone, resident, card and account numbers, and the numbers of street addresses
/// (`테헤란로 123` → `테헤란로 ***`, `101동 1203호` → `***동 ***호`).
pub fn mask_text(s: &str) -> String {
    let mut out: Vec<String> = vec![];
    let words: Vec<&str> = s.split(' ').collect();
    for (i, w) in words.iter().enumerate() {
        let prev = if i > 0 { words[i - 1] } else { "" };
        let digits = w.chars().filter(|c| c.is_ascii_digit()).count();
        let core = w.trim_end_matches(|c: char| !c.is_alphanumeric());
        let tail = &w[core.len()..];
        let m = if w.contains('@') && w.contains('.') {
            format!("{}{tail}", mask_email(core))
        } else if digits >= 9
            && w.trim_start_matches(|c: char| !c.is_ascii_digit())
                .starts_with("01")
        {
            mask_phone(w)
        } else if digits >= 9 && !w.contains("://") {
            mask_numbers(w)
        } else if digits > 0
            && w.chars()
                .all(|c| c.is_ascii_digit() || c == '-' || ",.".contains(c))
            && (prev.ends_with('로') || prev.ends_with('길') || prev.ends_with("번지"))
        {
            "***".into()
        } else if digits > 0
            && (core.ends_with('동') || core.ends_with('호') || core.ends_with("번지"))
            && core.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            let unit: String = core
                .chars()
                .skip_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            format!("***{unit}{tail}")
        } else {
            w.to_string()
        };
        out.push(m);
    }
    out.join(" ")
}

/// A CSV cell that a spreadsheet would not run as a formula.
pub fn csv_cell(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// Standard base64, for Basic authorization headers.
pub fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_contacts_and_encodes_base64() {
        assert_eq!(mask_name("김하늘"), "김*늘");
        assert_eq!(mask_name("이준"), "이*");
        assert_eq!(mask_email("kim@shop.kr"), "k**@shop.kr");
        assert_eq!(mask_phone("010-1234-5678"), "010-****-5678");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(csv_cell("=1+1"), "'=1+1");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
    }

    #[test]
    fn reads_common_time_texts() {
        assert_eq!(norm("2026-12-21 09:12").unwrap(), "2026-12-21T09:12:00");
        assert_eq!(norm("2026/12/21 09:12:30").unwrap(), "2026-12-21T09:12:30");
        assert_eq!(norm("2026-12-21").unwrap(), "2026-12-21T00:00:00");
        assert_eq!(
            minutes("2026-12-21T09:00:00", "2026-12-21T09:30:00"),
            Some(30.0)
        );
        let t = parse("2026-12-21T09:00:00").unwrap();
        assert_eq!(from_unix(to_unix(t)).unwrap(), t);
        assert_eq!(from_unix(to_unix(t) * 1000).unwrap(), t);
    }
}
