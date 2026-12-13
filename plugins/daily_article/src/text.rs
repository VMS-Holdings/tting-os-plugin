pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

pub fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF | 0x2E80..=0x303F | 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

fn char_em(c: char) -> f64 {
    if is_wide(c) {
        1.0
    } else if c == ' ' {
        0.28
    } else if "il.,:;'|!`".contains(c) {
        0.3
    } else if c.is_ascii_uppercase() || c.is_ascii_digit() || "mwMW%@&".contains(c) {
        0.66
    } else {
        0.55
    }
}

pub fn width(s: &str, size: f64) -> f64 {
    s.chars().map(char_em).sum::<f64>() * size
}

pub fn breaks_anywhere(lang: &str) -> bool {
    matches!(lang, "ja" | "zh-Hans")
}

fn tokens(text: &str, lang: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<String>| {
        if !word.is_empty() {
            out.push(std::mem::take(word));
        }
    };
    for c in text.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out);
            out.push(" ".into());
        } else if breaks_anywhere(lang) && is_wide(c) {
            flush(&mut word, &mut out);
            out.push(c.to_string());
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Greedy line breaking by estimated glyph width; the last kept line ends with "…" when text is cut.
pub fn wrap(text: &str, max: f64, size: f64, lang: &str, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for token in tokens(text.trim(), lang) {
        if token == " " {
            if !line.is_empty() {
                line.push(' ');
            }
            continue;
        }
        if width(&line, size) + width(&token, size) <= max {
            line.push_str(&token);
            continue;
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_string());
        }
        line = String::new();
        for c in token.chars() {
            if width(&line, size) + char_em(c) * size > max && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line.push(c);
        }
    }
    if !line.trim().is_empty() {
        lines.push(line.trim_end().to_string());
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            while !last.is_empty() && width(last, size) + size > max {
                last.pop();
            }
            last.push('…');
        }
    }
    lines
}

/// Narration split into subtitle chunks of at most two lines each.
pub fn subtitle_chunks(narration: &str, lang: &str, max: f64, size: f64) -> Vec<String> {
    let mut sentences: Vec<String> = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = narration.trim().chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        cur.push(c);
        let end = matches!(c, '。' | '！' | '？')
            || (matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace()));
        if end {
            sentences.push(std::mem::take(&mut cur).trim().to_string());
        }
    }
    if !cur.trim().is_empty() {
        sentences.push(cur.trim().to_string());
    }
    let mut out = Vec::new();
    for s in sentences.into_iter().filter(|s| !s.is_empty()) {
        let lines = wrap(&s, max, size, lang, usize::MAX);
        for pair in lines.chunks(2) {
            out.push(pair.join(if breaks_anywhere(lang) { "" } else { " " }));
        }
    }
    out
}

pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.chars().count() >= 60 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn clip(s: &str, max_chars: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    s.chars()
        .take(max_chars)
        .collect::<String>()
        .trim_end()
        .to_string()
}

pub fn domain(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_latin_on_spaces_and_cjk_anywhere() {
        let lines = wrap(
            "The quick brown fox jumps over the lazy dog",
            400.0,
            40.0,
            "en",
            9,
        );
        assert!(lines.len() > 1 && lines.iter().all(|l| width(l, 40.0) <= 400.0));
        assert!(lines.iter().all(|l| !l.starts_with(' ')));
        let ja = wrap(
            "日本語の文章は単語の間に空白がありません",
            300.0,
            50.0,
            "ja",
            9,
        );
        assert!(ja.len() > 1 && ja.iter().all(|l| width(l, 50.0) <= 300.0));
        let ko = wrap(
            "한국어는 띄어쓰기 단위로 줄을 바꿉니다",
            300.0,
            50.0,
            "ko",
            9,
        );
        assert!(ko.iter().all(|l| !l.starts_with(' ') && !l.ends_with(' ')));
    }

    #[test]
    fn truncates_with_ellipsis() {
        let lines = wrap(
            "one two three four five six seven eight nine ten",
            200.0,
            40.0,
            "en",
            2,
        );
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'));
    }

    #[test]
    fn splits_subtitles_by_sentence() {
        let chunks = subtitle_chunks("First point. Second point! 三つ目。", "en", 900.0, 50.0);
        assert_eq!(chunks, ["First point.", "Second point!", "三つ目。"]);
    }

    #[test]
    fn escapes_and_slugs() {
        assert_eq!(
            esc("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&apos;"
        );
        assert_eq!(slug("Hello, World: Rust 2026!"), "hello-world-rust-2026");
        assert_eq!(slug("한국어 제목 / 테스트"), "한국어-제목-테스트");
        assert_eq!(domain("https://www.example.com/a"), "example.com");
    }
}
