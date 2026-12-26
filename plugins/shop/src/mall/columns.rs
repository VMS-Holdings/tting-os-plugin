//! Finding columns by name, and the numbers and courier names in their cells.
use super::words;
use std::cell::RefCell;
use std::collections::HashMap;

pub type Names = &'static [&'static str];

/// Header names compare without spaces, line breaks and punctuation: they change between versions of a file.
pub fn key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

/// `주문일(결제확인전)` → `주문일`.
fn without_brackets(s: &str) -> String {
    let mut depth = 0;
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ if depth <= 0 => out.push(c),
            _ => {}
        }
    }
    out
}

pub struct Columns {
    exact: Vec<Vec<String>>,
    short: Vec<Vec<String>>,
    found: RefCell<HashMap<Names, Vec<usize>>>,
}

impl Columns {
    pub fn new<S: AsRef<str>>(head: &[S]) -> Self {
        let names = |h: &str| std::iter::once(key(h)).chain(words::korean(h)).collect();
        let head = || head.iter().map(AsRef::as_ref);
        Self {
            exact: head().map(names).collect(),
            short: head().map(|h| names(&without_brackets(h))).collect(),
            found: RefCell::default(),
        }
    }

    /// The columns with one of these names, the first name first, whole names before names without their brackets.
    pub fn find(&self, names: &[&str]) -> Vec<usize> {
        let mut out = vec![];
        for heads in [&self.exact, &self.short] {
            for name in names.iter().map(|n| key(n)) {
                for (i, _) in heads.iter().enumerate().filter(|(_, h)| h.contains(&name)) {
                    if !out.contains(&i) {
                        out.push(i);
                    }
                }
            }
        }
        out
    }

    pub fn has(&self, names: &[&str]) -> bool {
        !self.find(names).is_empty()
    }

    /// The first filled cell of the columns with these names.
    pub fn get<'a>(&self, row: &'a [String], names: Names) -> &'a str {
        let mut found = self.found.borrow_mut();
        pick(row, found.entry(names).or_insert_with(|| self.find(names)))
    }
}

pub fn pick<'a>(row: &'a [String], columns: &[usize]) -> &'a str {
    let mut cells = columns.iter().filter_map(|c| row.get(*c)).map(|s| s.trim());
    cells.find(|s| !s.is_empty()).unwrap_or("")
}

/// An order number as text. `None` when it was rounded to `2.02612E+15`.
pub fn id(s: &str) -> Option<String> {
    let s = s.trim();
    let digit = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rounded = s.split_once(['E', 'e']).is_some_and(|(a, b)| {
        b.strip_prefix('+').is_some_and(digit) && digit(&a.replacen('.', "", 1))
    });
    let whole = s.strip_suffix(".0").filter(|w| digit(w));
    (!rounded).then(|| whole.unwrap_or(s).to_string())
}

/// The number a cell starts with, without the hyphens and spaces shops refuse. Empty for `미발송` or `2박스`.
pub fn invoice_number(s: &str) -> String {
    let start = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || " -".contains(*c));
    let n: String = start.filter(char::is_ascii_alphanumeric).collect();
    if n.bytes().filter(u8::is_ascii_digit).count() < 8 {
        String::new()
    } else {
        n
    }
}

/// Handed over without a courier.
pub const BY_HAND: &str = "직접배송";

/// The courier's usual name, whatever way a file or a person writes it. Unknown names stay as they are.
pub fn courier(s: &str) -> String {
    const NAMES: [(&str, &[&str]); 6] = [
        ("CJ대한통운", &["cj", "대한통운", "씨제이"]),
        ("한진택배", &["한진", "hanjin"]),
        ("로젠택배", &["로젠", "logen"]),
        ("우체국택배", &["우체국", "epost"]),
        ("롯데택배", &["롯데", "lotte", "현대택배"]),
        (BY_HAND, &["직접", "직송"]),
    ];
    let k = key(s);
    let known = NAMES
        .iter()
        .find(|(_, words)| words.iter().any(|w| k.contains(w)));
    known.map_or(s.trim(), |(name, _)| name).to_string()
}
