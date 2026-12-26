use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Utc};

pub fn new_id() -> String {
    uuid::Uuid::now_v7().simple().to_string()
}

/// Stored times are UTC in this one form, so they sort as text.
pub fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn now() -> String {
    stamp(Utc::now())
}

pub fn ago(d: Duration) -> String {
    stamp(Utc::now() - d)
}

pub fn read_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// A stored time as this computer's clock shows it: `2026-12-26 10:41`.
pub fn local(s: &str) -> String {
    read_time(s)
        .map(|t| {
            t.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| s.to_string())
}

pub fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

/// The first moment of a local day, stored form.
pub fn day_start(day: &str) -> Option<String> {
    let d = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    Local
        .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
        .earliest()
        .map(|t| stamp(t.with_timezone(&Utc)))
}

/// Times in files have no zone: they are this computer's.
pub fn from_local(t: NaiveDateTime) -> Option<String> {
    Local
        .from_local_datetime(&t)
        .earliest()
        .map(|t| stamp(t.with_timezone(&Utc)))
}

/// `2026-12-26 10:41:02`, `2026.12.26 10:41`, `2026/12/26`, `20261226`, RFC 3339.
pub fn parse_when(s: &str) -> Option<String> {
    let s = s.trim();
    if let Some(t) = read_time(s) {
        return Some(stamp(t));
    }
    let s = s.replace(['.', '/'], "-").replace('T', " ");
    let s = s.trim().trim_end_matches('-').trim();
    for f in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, f) {
            return from_local(t);
        }
    }
    for f in ["%Y-%m-%d", "%Y%m%d", "%Y- %m- %d"] {
        if let Ok(d) = NaiveDate::parse_from_str(s, f) {
            return from_local(d.and_hms_opt(0, 0, 0)?);
        }
    }
    None
}

/// The number in `14,200원`, `US $9.80` or `1.234,56`. No digits: `None`.
pub fn number(s: &str) -> Option<f64> {
    let kept: String = s
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
        .collect();
    let kept = kept.trim_end_matches(['.', ',', '-']);
    let decimal_comma = kept
        .rsplit_once(',')
        .is_some_and(|(head, tail)| !tail.contains('.') && (head.contains('.') || (tail.len() != 3 && !head.contains(','))));
    let plain = if decimal_comma {
        kept.replace('.', "").replace(',', ".")
    } else {
        kept.replace(',', "")
    };
    plain
        .parse::<f64>()
        .ok()
        .filter(|_| s.chars().any(|c| c.is_ascii_digit()))
}

pub fn clip(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        t.chars().take(max).collect()
    }
}

pub fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numbers_people_write() {
        for (s, v) in [
            ("14,200원", 14200.0),
            ("US $9.80", 9.8),
            ("¥ 28.50", 28.5),
            ("1.234,56 €", 1234.56),
            ("12,5", 12.5),
            ("1,299.50", 1299.5),
            ("1,234,567.8", 1234567.8),
            ("-3,000", -3000.0),
        ] {
            assert_eq!(number(s), Some(v), "{s}");
        }
        assert_eq!(number("원"), None);
    }

    #[test]
    fn reads_times_from_files() {
        let t = parse_when("2026-12-26 10:41:02").unwrap();
        assert_eq!(local(&t), "2026-12-26 10:41");
        assert_eq!(parse_when("2026.12.26 10:41:00").map(|t| local(&t)), Some("2026-12-26 10:41".into()));
        assert_eq!(parse_when("20261226").map(|t| local(&t)), Some("2026-12-26 00:00".into()));
        assert_eq!(parse_when("2026-12-26T01:41:00Z").as_deref(), Some("2026-12-26T01:41:00Z"));
        assert_eq!(parse_when("hello"), None);
    }
}
