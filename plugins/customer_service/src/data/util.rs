use chrono::{NaiveDate, NaiveDateTime};

pub fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A SQL identifier in double quotes, with inner quotes doubled. Same rule in SQLite and Postgres.
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('\0', "").replace('"', "\"\""))
}

/// Parses a number written the way spreadsheets export it: `1,234.5`, ` 12 `, `-3`, `45%` (as 45).
pub fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim().trim_end_matches('%').replace(',', "");
    if t.is_empty() || t == "-" || t.starts_with('+') && t.len() == 1 {
        return None;
    }
    let t = t.strip_prefix('+').unwrap_or(&t);
    if t.chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E')
    {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::{compact_number, format_value};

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
        assert_eq!(
            parse_date("2026/12/21 10:31").as_deref(),
            Some("2026-12-21 10:31:00")
        );
        assert_eq!(parse_date("2026-12-21").as_deref(), Some("2026-12-21"));
        assert_eq!(parse_date("2026.12.21.").as_deref(), Some("2026-12-21"));
        assert_eq!(
            parse_date("2026-12-21T01:00:00Z").as_deref(),
            Some("2026-12-21 01:00:00")
        );
        assert_eq!(parse_date("Q-184021"), None);
        assert_eq!(next_day("2026-12-31").as_deref(), Some("2027-01-01"));
        assert_eq!(ident("a\"b"), "\"a\"\"b\"");
    }
}
