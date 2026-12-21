//! Reading CSV text, CSV addresses and workbooks into typed tables.
use crate::data::model::Column;
use crate::data::util::{parse_date, parse_number};
use rusqlite::types::Value as Sql;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

pub const MAX_ROWS: usize = 1_000_000;
pub const MAX_COLUMNS: usize = 200;
pub const MAX_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Default, Clone)]
pub struct Raw {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// UTF-8 (with or without BOM), else EUC-KR / CP949 the way Korean Excel writes CSV.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::EUC_KR.decode(bytes).0.into_owned(),
    }
}

fn delimiter(text: &str) -> u8 {
    let first = text.lines().next().unwrap_or_default();
    let count = |c: char| first.matches(c).count();
    [(b'\t', count('\t')), (b';', count(';')), (b',', count(','))]
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .filter(|(_, n)| *n > 0)
        .map(|(d, _)| d)
        .unwrap_or(b',')
}

/// Column names: blank ones become `column N`, repeated ones get ` 2`, ` 3`.
pub fn clean_names(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, n) in names.into_iter().enumerate() {
        let base = {
            let t = n.trim().replace(['\n', '\r', '\0'], " ");
            if t.is_empty() {
                format!("column {}", i + 1)
            } else {
                t.chars().take(120).collect()
            }
        };
        let mut name = base.clone();
        let mut k = 2;
        while out.iter().any(|o| o.eq_ignore_ascii_case(&name)) {
            name = format!("{base} {k}");
            k += 1;
        }
        out.push(name);
    }
    out
}

fn finish(
    mut columns: Vec<String>,
    mut rows: Vec<Vec<String>>,
    header: bool,
) -> Result<Raw, String> {
    let width = rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .max(columns.len());
    if width == 0 {
        return Err("error.empty_file".into());
    }
    if width > MAX_COLUMNS {
        return Err("error.too_many_columns".into());
    }
    if !header {
        columns = (1..=width).map(|i| format!("column {i}")).collect();
    }
    columns.resize(width, String::new());
    for r in rows.iter_mut() {
        r.resize(width, String::new());
    }
    rows.retain(|r| r.iter().any(|v| !v.trim().is_empty()));
    Ok(Raw {
        columns: clean_names(columns),
        rows,
    })
}

pub fn parse_csv(text: &str, header: bool) -> Result<Raw, String> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter(text))
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut records = reader.records();
    let columns = if header {
        match records.next() {
            Some(r) => r
                .map_err(|_| "error.bad_csv".to_string())?
                .iter()
                .map(String::from)
                .collect(),
            None => return Err("error.empty_file".into()),
        }
    } else {
        vec![]
    };
    let mut rows = Vec::new();
    for r in records {
        let r = r.map_err(|_| "error.bad_csv".to_string())?;
        rows.push(r.iter().map(String::from).collect());
        if rows.len() > MAX_ROWS {
            return Err("error.too_many_rows".into());
        }
    }
    finish(columns, rows, header)
}

/// A Google Sheets edit link becomes its CSV export link; other addresses stay as they are.
pub fn csv_address(url: &str) -> String {
    let url = url.trim();
    if let Some(rest) = url.strip_prefix("https://docs.google.com/spreadsheets/d/")
        && !rest.contains("/export")
        && !rest.contains("output=csv")
    {
        let id = rest.split('/').next().unwrap_or_default();
        let gid = url
            .split(['#', '?', '&'])
            .find_map(|p| p.strip_prefix("gid="));
        return match gid {
            Some(g) => {
                format!("https://docs.google.com/spreadsheets/d/{id}/export?format=csv&gid={g}")
            }
            None => format!("https://docs.google.com/spreadsheets/d/{id}/export?format=csv"),
        };
    }
    url.to_string()
}

pub fn valid_url(url: &str) -> bool {
    url::Url::parse(url.trim())
        .ok()
        .is_some_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

/// Downloads a CSV address. Errors are `HTTP <code>` or locale keys.
pub fn fetch(url: &str) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(90))
        .redirects(5)
        .build();
    let resp = match agent
        .get(&csv_address(url))
        .set("User-Agent", "tting-task-manager customer_service")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => return Err(format!("HTTP {code}")),
        Err(e) => {
            eprintln!("fetch {url}: {e}");
            return Err("error.fetch".into());
        }
    };
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "error.fetch".to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("error.too_large".into());
    }
    let text = decode(&bytes);
    if text.trim_start().starts_with('<') {
        return Err("error.not_csv".into());
    }
    Ok(text)
}

fn cell_text(d: &calamine::Data) -> String {
    use calamine::{Data, DataType};
    match d {
        Data::Empty | Data::Error(_) => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                f.to_string()
            }
        }
        Data::Bool(b) => b.to_string(),
        Data::DateTime(_) => d
            .as_datetime()
            .map(|t| {
                if t.time() == chrono::NaiveTime::MIN {
                    t.format("%Y-%m-%d").to_string()
                } else {
                    t.format("%Y-%m-%d %H:%M:%S").to_string()
                }
            })
            .unwrap_or_default(),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
    }
}

pub fn sheet_names(path: &Path) -> Result<Vec<String>, String> {
    use calamine::Reader;
    let wb = calamine::open_workbook_auto(path).map_err(|e| {
        eprintln!("workbook {}: {e}", path.display());
        "error.bad_workbook".to_string()
    })?;
    Ok(wb.sheet_names())
}

/// Each chosen sheet (all when `sheets` is empty) as a table. Empty sheets are skipped.
pub fn read_workbook(
    path: &Path,
    sheets: &[String],
    header: bool,
) -> Result<Vec<(String, Raw)>, String> {
    use calamine::Reader;
    let mut wb = calamine::open_workbook_auto(path).map_err(|e| {
        eprintln!("workbook {}: {e}", path.display());
        "error.bad_workbook".to_string()
    })?;
    let names: Vec<String> = wb
        .sheet_names()
        .into_iter()
        .filter(|n| sheets.is_empty() || sheets.contains(n))
        .collect();
    let mut out = Vec::new();
    for name in names {
        let range = wb
            .worksheet_range(&name)
            .map_err(|_| "error.bad_workbook".to_string())?;
        let mut rows: Vec<Vec<String>> = range
            .rows()
            .map(|r| r.iter().map(cell_text).collect())
            .collect();
        if rows.len() > MAX_ROWS {
            return Err("error.too_many_rows".into());
        }
        let columns = if header && !rows.is_empty() {
            rows.remove(0)
        } else {
            vec![]
        };
        if let Ok(raw) = finish(columns, rows, header) {
            out.push((name, raw));
        }
    }
    if out.is_empty() {
        return Err("error.empty_file".into());
    }
    Ok(out)
}

/// Number when every filled cell is a number, date when every filled cell is a date, else text.
pub fn infer_kinds(raw: &Raw) -> Vec<Column> {
    raw.columns
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut filled = raw
                .rows
                .iter()
                .map(|r| r[i].trim())
                .filter(|v| !v.is_empty())
                .peekable();
            let kind = if filled.peek().is_none() {
                "text"
            } else {
                let vals: Vec<&str> = filled.take(5000).collect();
                if vals.iter().all(|v| parse_number(v).is_some()) {
                    "number"
                } else if vals.iter().all(|v| parse_date(v).is_some()) {
                    "date"
                } else {
                    "text"
                }
            };
            Column {
                name: name.clone(),
                kind: kind.into(),
            }
        })
        .collect()
}

/// One cell stored the way its column kind says. Cells that do not fit become NULL.
pub fn typed(value: &str, kind: &str) -> Sql {
    let v = value.trim();
    if v.is_empty() {
        return Sql::Null;
    }
    match kind {
        "number" => parse_number(v).map(Sql::Real).unwrap_or(Sql::Null),
        "date" => parse_date(v).map(Sql::Text).unwrap_or(Sql::Null),
        _ => Sql::Text(value.to_string()),
    }
}

pub fn typed_rows(raw: &Raw, columns: &[Column]) -> Vec<Vec<Sql>> {
    raw.rows
        .iter()
        .map(|r| {
            columns
                .iter()
                .enumerate()
                .map(|(i, c)| typed(&r[i], &c.kind))
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_csv_with_types_and_odd_headers() {
        let raw = parse_csv(
            "\u{feff}id,at,n,,n\nQ-1,2026-12-21 10:31,\"1,200\",x,1\nQ-2,2026/12/20,3,,2\n,,,,\n",
            true,
        )
        .unwrap();
        assert_eq!(raw.columns, vec!["id", "at", "n", "column 4", "n 2"]);
        assert_eq!(raw.rows.len(), 2);
        let kinds: Vec<String> = infer_kinds(&raw).into_iter().map(|c| c.kind).collect();
        assert_eq!(kinds, vec!["text", "date", "number", "text", "number"]);
        let semi = parse_csv("a;b\n1;2\n", true).unwrap();
        assert_eq!(semi.columns, vec!["a", "b"]);
        let no_header = parse_csv("1,2\n3,4\n", false).unwrap();
        assert_eq!(no_header.columns, vec!["column 1", "column 2"]);
        assert_eq!(no_header.rows.len(), 2);
        assert!(matches!(typed("1,200", "number"), Sql::Real(v) if v == 1200.0));
        assert!(matches!(typed("abc", "number"), Sql::Null));
    }

    #[test]
    fn decodes_korean_excel_csv() {
        let (bytes, _, _) = encoding_rs::EUC_KR.encode("채널,수\n전화,3\n");
        let raw = parse_csv(&decode(&bytes), true).unwrap();
        assert_eq!(raw.columns[0], "채널");
        assert_eq!(raw.rows[0][0], "전화");
    }

    #[test]
    fn turns_sheet_links_into_csv_exports() {
        assert_eq!(
            csv_address("https://docs.google.com/spreadsheets/d/abc/edit#gid=12"),
            "https://docs.google.com/spreadsheets/d/abc/export?format=csv&gid=12"
        );
        let direct = "https://docs.google.com/spreadsheets/d/abc/export?format=csv";
        assert_eq!(csv_address(direct), direct);
        assert!(valid_url("https://a.dev/x.csv") && !valid_url("file:///etc/passwd"));
    }
}
