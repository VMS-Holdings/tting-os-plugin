//! Small helpers: ids, time, number text (same rule as data_link `format_value`), base64, CSV and a stored ZIP.
use chrono::{SecondsFormat, Utc};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 16 hex characters, unique inside one process.
pub fn new_id() -> String {
    let micros = Utc::now().timestamp_micros() as u64;
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let mixed = micros.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (n.wrapping_add(std::process::id() as u64) << 7);
    format!("{:016x}", mixed)
}

pub fn clip(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// A file name part without path separators or characters Windows refuses.
pub fn safe_name(s: &str) -> String {
    let t: String = s
        .trim()
        .chars()
        .map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .take(80)
        .collect();
    let t = t.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if t.is_empty() { "export".into() } else { t }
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

/// Standard base64 (with or without padding, whitespace ignored). `None` on any other character.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// One CSV field: quoted when it holds a comma, quote or line break.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV text with a BOM so spreadsheet apps read UTF-8.
pub fn csv(rows: &[Vec<String>]) -> String {
    let mut out = String::from("\u{feff}");
    for r in rows {
        out.push_str(&r.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A ZIP archive with stored (uncompressed) entries. Names are UTF-8 (flag bit 11).
pub fn zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let n = name.as_bytes();
        let size = data.len() as u32;
        let mut local = Vec::new();
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0x0800u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // stored
        local.extend_from_slice(&0u16.to_le_bytes()); // time
        local.extend_from_slice(&0x5821u16.to_le_bytes()); // date 2024-01-01
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&(n.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(n);
        out.extend_from_slice(&local);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x5821u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(n.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0u8; 8]); // extra, comment, disk, internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(n);
    }
    let start = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_values_past_eight_digits() {
        assert_eq!(format_value(1_285_000_000.0, "원", "ko"), "12.85억원");
        assert_eq!(compact_number(99_999_999.0, "ko"), "99,999,999");
        assert_eq!(compact_number(-300_000_000.0, "ko"), "-3억");
        assert_eq!(compact_number(1_290_000_000.0, "en"), "1.29B");
        assert_eq!(format_value(42.0, "min", "en"), "42 min");
        assert_eq!(format_value(91.2, "%", "ko"), "91.2%");
    }

    #[test]
    fn decodes_base64_and_writes_csv() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert!(base64_decode("a$b").is_none());
        let text = csv(&[vec!["a,b".into(), "say \"hi\"".into()], vec!["1".into(), "2".into()]]);
        assert_eq!(text, "\u{feff}\"a,b\",\"say \"\"hi\"\"\"\r\n1,2\r\n");
        assert_eq!(safe_name("CS 운영/12월: 보고"), "CS 운영_12월_ 보고");
        assert_eq!(safe_name(" .. "), "export");
    }

    #[test]
    fn zip_has_entries_with_checksums() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let z = zip(&[("a.csv".into(), b"x,y\r\n".to_vec()), ("채널.csv".into(), b"1".to_vec())]);
        assert_eq!(&z[..4], &[0x50, 0x4b, 0x03, 0x04]);
        let end = &z[z.len() - 22..];
        assert_eq!(&end[..4], &[0x50, 0x4b, 0x05, 0x06]);
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        assert!(z.windows("채널.csv".len()).any(|w| w == "채널.csv".as_bytes()));
    }
}
