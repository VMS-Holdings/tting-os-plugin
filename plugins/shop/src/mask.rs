//! Hides who a person is before text goes to a model.
use crate::util::digits;

fn is_phone(run: &str) -> bool {
    let d = digits(run);
    (9..=15).contains(&d.len()) && (d.starts_with('0') || run.starts_with('+')) && !run.starts_with("0.")
}

fn phones(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if is_phone(run) {
            let tail: String = run.chars().rev().take_while(|c| !c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
            out.push_str("[phone]");
            out.push_str(&tail);
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if c.is_ascii_digit() || (c == '+' && run.is_empty()) || (matches!(c, '-' | ' ' | '(' | ')' | '.') && !run.is_empty()) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

fn emails(text: &str) -> String {
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '%');
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut n = 0;
    while n < chars.len() {
        if chars[n] == '@' && n + 1 < chars.len() && part(chars[n + 1]) && out.chars().last().is_some_and(part) {
            while out.chars().last().is_some_and(part) {
                out.pop();
            }
            n += 1;
            while n < chars.len() && part(chars[n]) {
                n += 1;
            }
            out.push_str("[email]");
        } else {
            out.push(chars[n]);
            n += 1;
        }
    }
    out
}

/// `12`, `12-3`, `12번지`, `12,`: a house number, not an amount like `2개`.
fn is_house(w: &str) -> bool {
    let rest = w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-');
    w.starts_with(|c: char| c.is_ascii_digit()) && ["", ",", ".", "번지", "번지,", "길", "에", "으로", "로"].contains(&rest)
}

/// `101동`, `1203호로`: how many digits, and which of the two.
fn unit(w: &str) -> Option<(usize, char)> {
    let n = w.chars().take_while(char::is_ascii_digit).count();
    let c = w.chars().nth(n)?;
    (n > 0 && matches!(c, '동' | '호')).then_some((n, c))
}

/// Street addresses as Korea writes them: `월드컵로 12 101동 1203호`.
fn streets(text: &str) -> String {
    let words: Vec<&str> = text.split_inclusive(char::is_whitespace).collect();
    let mut out = String::new();
    let mut n = 0;
    while n < words.len() {
        let w = words[n].trim();
        let road = w.chars().count() >= 3 && (w.ends_with('로') || w.ends_with('길')) && words.get(n + 1).is_some_and(|x| is_house(x.trim()));
        let flat = unit(w).is_some_and(|(d, c)| d >= 3 && c == '동');
        if !road && !flat {
            out.push_str(words[n]);
            n += 1;
            continue;
        }
        n += if road { 2 } else { 1 };
        while words.get(n).is_some_and(|x| unit(x.trim()).is_some()) {
            n += 1;
        }
        out.push_str("[address] ");
    }
    out
}

/// `known`: what is on file about the person, such as the name and the address.
pub fn hide(text: &str, known: &[(&str, &str)]) -> String {
    let mut t = text.to_string();
    for (what, v) in known {
        if v.chars().count() >= 2 {
            t = t.replace(v, &format!("[{what}]"));
        }
    }
    streets(&phones(&emails(&t))).trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_people_and_keeps_the_question() {
        let t = "한지우입니다. 010-0000-1204 로 전화 주세요. jiwoo.han@example.com, 월드컵로 12 101동 1203호로 보내 주세요. 주문번호 2026122610071 언제 와요?";
        let h = hide(t, &[("name", "한지우")]);
        assert_eq!(h, "[name]입니다. [phone] 로 전화 주세요. [email], [address] 보내 주세요. 주문번호 2026122610071 언제 와요?");
        assert_eq!(hide("Call +82 10 0000 1204.", &[]), "Call [phone].");
        for t in ["3개 14,200원, 500ml", "택배로 2개 보내 주세요", "24호로 바꿔 주세요"] {
            assert_eq!(hide(t, &[]), t);
        }
    }
}
