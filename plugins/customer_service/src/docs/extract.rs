//! Reads a file into paragraphs: Markdown and text by blank lines and headings, CSV by groups of rows,
//! HTML after removing tags, PDF page by page (text only, no OCR).
use crate::docs::model::Para;
use sha2::{Digest, Sha256};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

pub const EXTENSIONS: [&str; 8] = ["md", "markdown", "txt", "csv", "tsv", "html", "htm", "pdf"];
pub const MAX_BYTES: u64 = 30 * 1024 * 1024;
const LONG: usize = 900;
const SHORT: usize = 40;
const CSV_ROWS: usize = 5;

pub fn supported(path: &Path) -> bool {
    ext(path).is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

fn ext(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase())
}

pub fn hash(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// UTF-8 (with or without BOM), UTF-16 with BOM, else EUC-KR (CP949), which Korean Windows tools still write.
pub fn decode(bytes: &[u8]) -> String {
    if let Some((enc, _)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode(bytes).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::EUC_KR.decode(bytes).0.into_owned(),
    }
}

/// Paragraphs of a file. An empty list means the file has no text (a scanned PDF): the scope shows `글자 없음`.
pub fn extract(path: &Path, bytes: &[u8]) -> Result<Vec<Para>, String> {
    let kind = ext(path).unwrap_or_default();
    let paras = match kind.as_str() {
        "pdf" => pdf(bytes)?,
        "csv" => csv(&decode(bytes), b','),
        "tsv" => csv(&decode(bytes), b'\t'),
        "html" | "htm" => split_text(&html_text(&decode(bytes)), false, ""),
        "md" | "markdown" => split_text(&decode(bytes), true, ""),
        _ => split_text(&decode(bytes), false, ""),
    };
    Ok(paras
        .into_iter()
        .filter(|p| p.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2)
        .collect())
}

fn pdf(bytes: &[u8]) -> Result<Vec<Para>, String> {
    // pdf-extract panics on some broken files; a panic is reported as a read error for that file only.
    let pages = catch_unwind(AssertUnwindSafe(|| {
        pdf_extract::extract_text_from_mem_by_pages(bytes)
    }))
    .map_err(|_| "error.pdf".to_string())?
    .map_err(|_| "error.pdf".to_string())?;
    let mut out = vec![];
    for (i, page) in pages.iter().enumerate() {
        out.extend(split_text(page, false, &format!("p:{}", i + 1)));
    }
    Ok(out)
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Strips Markdown marks that carry no meaning in a search result.
fn md_line(line: &str) -> String {
    let t = line.trim();
    let t = t.trim_start_matches('>').trim_start();
    let t = t
        .strip_prefix("- [ ] ")
        .or_else(|| t.strip_prefix("- [x] "))
        .unwrap_or(t);
    let t = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("+ "))
        .unwrap_or(t);
    t.replace("**", "").replace("__", "").replace('`', "")
}

/// Splits text into paragraphs at blank lines (and Markdown headings), merges very short ones into the next one
/// and cuts long ones at sentence ends. `loc` is the page for PDF; for Markdown it is the nearest heading.
pub fn split_text(text: &str, markdown: bool, loc: &str) -> Vec<Para> {
    let mut text = text.replace("\r\n", "\n").replace('\r', "\n");
    if markdown
        && text.starts_with("---\n")
        && let Some(end) = text[4..].find("\n---")
    {
        text = text[4 + end + 4..].to_string();
    }
    let mut blocks: Vec<Para> = vec![];
    let mut heading = loc.to_string();
    let mut cur: Vec<String> = vec![];
    let mut in_code = false;
    let flush = |cur: &mut Vec<String>, blocks: &mut Vec<Para>, heading: &str| {
        let joined = squash(&cur.join(" "));
        if !joined.is_empty() {
            blocks.push(Para {
                loc: heading.to_string(),
                text: joined,
            });
        }
        cur.clear();
    };
    for line in text.lines() {
        if markdown && line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut cur, &mut blocks, &heading);
            continue;
        }
        if markdown && !in_code && line.starts_with('#') {
            flush(&mut cur, &mut blocks, &heading);
            heading = squash(line.trim_start_matches('#'));
            continue;
        }
        cur.push(if markdown {
            md_line(line)
        } else {
            line.trim().to_string()
        });
    }
    flush(&mut cur, &mut blocks, &heading);

    // Merge short paragraphs into the next one under the same heading.
    let mut merged: Vec<Para> = vec![];
    let mut carry: Option<Para> = None;
    for b in blocks {
        let b = match carry.take() {
            Some(c) if c.loc == b.loc => Para {
                loc: b.loc,
                text: format!("{} {}", c.text, b.text),
            },
            Some(c) => {
                merged.push(c);
                b
            }
            None => b,
        };
        if b.text.chars().count() < SHORT {
            carry = Some(b);
        } else {
            merged.push(b);
        }
    }
    if let Some(c) = carry {
        match merged.last_mut() {
            Some(last)
                if last.loc == c.loc
                    && last.text.chars().count() + c.text.chars().count() < LONG =>
            {
                last.text = format!("{} {}", last.text, c.text)
            }
            _ => merged.push(c),
        }
    }
    merged.into_iter().flat_map(|p| cut_long(&p)).collect()
}

/// Cuts a long paragraph at sentence ends into pieces of about `LONG` characters.
fn cut_long(p: &Para) -> Vec<Para> {
    if p.text.chars().count() <= LONG {
        return vec![p.clone()];
    }
    let mut out = vec![];
    let mut cur = String::new();
    let chars: Vec<char> = p.text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        cur.push(chars[i]);
        let end = matches!(chars[i], '.' | '!' | '?' | '。' | '！' | '？')
            && chars.get(i + 1).is_none_or(|c| c.is_whitespace());
        let n = cur.chars().count();
        if (end && n >= LONG * 2 / 3) || n >= LONG + 200 {
            out.push(Para {
                loc: p.loc.clone(),
                text: cur.trim().to_string(),
            });
            cur.clear();
        }
        i += 1;
    }
    if !cur.trim().is_empty() {
        out.push(Para {
            loc: p.loc.clone(),
            text: cur.trim().to_string(),
        });
    }
    out
}

/// Rows as `column: value` lines, a few rows per paragraph, located as `r:<first>-<last>` (header is row 1).
fn csv(text: &str, delimiter: u8) -> Vec<Para> {
    let mut reader = csv_reader(text, delimiter);
    let mut rows = reader.records();
    let header: Vec<String> = match rows.next() {
        Some(Ok(h)) => h.iter().map(|s| s.trim().to_string()).collect(),
        _ => return vec![],
    };
    let mut out = vec![];
    let mut cur: Vec<String> = vec![];
    let mut first = 2;
    let mut n = 1;
    for row in rows.flatten() {
        n += 1;
        let line: Vec<String> = row
            .iter()
            .enumerate()
            .filter(|(_, v)| !v.trim().is_empty())
            .map(|(i, v)| {
                format!(
                    "{}: {}",
                    header.get(i).map(String::as_str).unwrap_or(""),
                    squash(v)
                )
            })
            .collect();
        if !line.is_empty() {
            cur.push(line.join(", "));
        }
        if cur.len() >= CSV_ROWS {
            out.push(Para {
                loc: format!("r:{first}-{n}"),
                text: cur.join(" / "),
            });
            cur.clear();
            first = n + 1;
        }
    }
    if !cur.is_empty() {
        out.push(Para {
            loc: format!("r:{first}-{n}"),
            text: cur.join(" / "),
        });
    }
    out
}

/// A tiny CSV reader: quotes, doubled quotes and newlines inside quotes.
struct CsvReader {
    rows: Vec<Vec<String>>,
}

struct Record(Vec<String>);

impl Record {
    fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

impl CsvReader {
    fn records(&mut self) -> impl Iterator<Item = Result<Record, ()>> + '_ {
        self.rows.drain(..).map(|r| Ok(Record(r)))
    }
}

fn csv_reader(text: &str, delimiter: u8) -> CsvReader {
    let d = delimiter as char;
    let mut rows = vec![];
    let mut row = vec![];
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == d {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            if row.iter().any(|f: &String| !f.trim().is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else {
            field.push(c);
        }
    }
    row.push(field);
    if row.iter().any(|f| !f.trim().is_empty()) {
        rows.push(row);
    }
    CsvReader { rows }
}

/// Visible text of an HTML page: scripts, styles and tags removed, block tags become paragraph breaks.
pub fn html_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    let bytes = html.as_bytes();
    while i < html.len() {
        if bytes[i] == b'<' {
            let rest = &lower[i..];
            let skip_block = ["<script", "<style", "<noscript", "<template"]
                .iter()
                .find(|t| rest.starts_with(**t));
            if let Some(tag) = skip_block {
                let close = format!("</{}", &tag[1..]);
                i = lower[i..].find(&close).map(|p| i + p).unwrap_or(html.len());
                i = lower[i..]
                    .find('>')
                    .map(|p| i + p + 1)
                    .unwrap_or(html.len());
                continue;
            }
            if rest.starts_with("<!--") {
                i = lower[i..]
                    .find("-->")
                    .map(|p| i + p + 3)
                    .unwrap_or(html.len());
                continue;
            }
            let end = lower[i..]
                .find('>')
                .map(|p| i + p + 1)
                .unwrap_or(html.len());
            let name: String = lower[i + 1..end.min(lower.len())]
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            if [
                "p",
                "div",
                "br",
                "li",
                "tr",
                "h1",
                "h2",
                "h3",
                "h4",
                "h5",
                "h6",
                "section",
                "article",
                "table",
                "ul",
                "ol",
                "blockquote",
                "hr",
            ]
            .contains(&name.as_str())
            {
                out.push_str("\n\n");
            } else {
                out.push(' ');
            }
            i = end;
            continue;
        }
        let next = html[i..].find('<').map(|p| i + p).unwrap_or(html.len());
        out.push_str(&entities(&html[i..next]));
        i = next;
    }
    out
}

fn entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_paragraphs_keep_their_heading() {
        let md = "---\ntitle: x\n---\n# 반품 정책\n\n## 4절 불량 판정\n\n봉제 불량, 오염, 파손과 함께 지퍼, 단추 등 부자재 고장은 상품 불량으로 판정한다.\n불량 교환과 반품은 수령일로부터 30일 이내 접수된 건에 한해 처리한다.\n\n짧은 줄\n\n- 회수는 계약 택배사로 한다. 고객이 다른 택배로 보냈다면 기본 운임 3,500원까지 돌려준다.\n";
        let p = split_text(md, true, "");
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(p[0].loc, "4절 불량 판정");
        assert!(p[0].text.starts_with("봉제 불량"));
        assert!(p[0].text.contains("30일 이내"));
        assert!(p[1].text.starts_with("짧은 줄 회수는"), "{}", p[1].text);
        assert!(!p.iter().any(|x| x.text.contains("title:")));
    }

    #[test]
    fn long_paragraphs_are_cut_at_sentence_ends() {
        let s = "가나다라마바사 아자차카 타파하. ".repeat(80);
        let p = split_text(&s, false, "p:3");
        assert!(p.len() >= 2);
        assert!(
            p.iter()
                .all(|x| x.loc == "p:3" && x.text.chars().count() <= LONG + 200)
        );
        assert!(p[0].text.ends_with('.'));
    }

    #[test]
    fn csv_rows_become_paragraphs() {
        let p = csv(
            "문의ID,채널,본문\nQ-1,전화,\"환불, 언제 되나요\"\nQ-2,이메일,교환 문의\n",
            b',',
        );
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].loc, "r:2-3");
        assert!(p[0].text.contains("본문: 환불, 언제 되나요"));
    }

    #[test]
    fn html_text_drops_scripts_and_tags() {
        let t = html_text(
            "<html><head><style>p{}</style><script>var a='<p>';</script></head><body><h1>제목</h1><p>본문 &amp; 내용</p><!-- x --></body></html>",
        );
        let p = split_text(&t, false, "");
        let all: Vec<&str> = p.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(all.join("|"), "제목 본문 & 내용");
    }

    #[test]
    fn decodes_euc_kr_and_bom() {
        let (bytes, _, _) = encoding_rs::EUC_KR.encode("반품 규정");
        assert_eq!(decode(&bytes), "반품 규정");
        assert_eq!(decode("\u{feff}abc".as_bytes()), "abc");
        assert_eq!(hash(b"abc").len(), 64);
    }

    #[test]
    fn broken_pdf_is_a_read_error() {
        assert_eq!(
            extract(Path::new("a.pdf"), b"not a pdf").unwrap_err(),
            "error.pdf"
        );
        assert!(supported(Path::new("x/정책.MD")));
        assert!(!supported(Path::new("x/a.docx")));
    }
}
