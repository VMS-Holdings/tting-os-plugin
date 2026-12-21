//! Paragraph search: words of the question (Korean particles removed) are looked up in the trigram index,
//! and the found paragraphs are ranked with BM25 weighted by how many of the words they contain.
use crate::docs::model::Hit;
use crate::docs::store::Store;
use std::collections::HashMap;

/// Particles and endings removed from the end of a Korean word, longest first.
const SUFFIXES: [&str; 44] = [
    "에서는",
    "으로는",
    "에게서",
    "까지는",
    "이라도",
    "하려면",
    "하나요",
    "인가요",
    "되나요",
    "었나요",
    "았나요",
    "했나요",
    "합니까",
    "입니까",
    "나요",
    "해요",
    "에서",
    "으로",
    "에게",
    "까지",
    "부터",
    "이나",
    "이랑",
    "하고",
    "하면",
    "인데",
    "한테",
    "처럼",
    "보다",
    "은",
    "는",
    "이",
    "가",
    "을",
    "를",
    "에",
    "의",
    "도",
    "만",
    "로",
    "와",
    "과",
    "요",
    "면",
];

const STOPWORDS: [&str; 46] = [
    "누가",
    "무엇",
    "뭐",
    "뭔가요",
    "어떻게",
    "언제",
    "어디",
    "어디서",
    "왜",
    "얼마",
    "얼마나",
    "있나요",
    "있어요",
    "없나요",
    "되나요",
    "하나요",
    "내나요",
    "어떤",
    "무슨",
    "그리고",
    "그런데",
    "the",
    "and",
    "for",
    "are",
    "does",
    "what",
    "how",
    "when",
    "where",
    "who",
    "why",
    "can",
    "with",
    "this",
    "that",
    "from",
    "will",
    "should",
    "have",
    "has",
    "was",
    "were",
    "you",
    "your",
    "which",
];

fn hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

fn cjk(c: char) -> bool {
    hangul(c) || ('\u{3040}'..='\u{30FF}').contains(&c) || ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn stem(word: &str) -> String {
    if !word.chars().last().is_some_and(hangul) {
        return word.to_string();
    }
    let mut w = word.to_string();
    for _ in 0..2 {
        let Some(s) = SUFFIXES
            .iter()
            .find(|s| w.ends_with(**s) && w.chars().count() - s.chars().count() >= 2)
        else {
            break;
        };
        w.truncate(w.len() - s.len());
    }
    w
}

fn han(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn hiragana(c: char) -> bool {
    ('\u{3040}'..='\u{309F}').contains(&c)
}

fn katakana(c: char) -> bool {
    ('\u{30A0}'..='\u{30FF}').contains(&c)
}

/// Japanese and Chinese are written without spaces, so a whole clause arrives as one word: kanji and hanzi are
/// looked up two at a time, katakana words whole, and hiragana (particles and endings) only behind a single kanji.
fn unspaced(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let kind = |c: char| match c {
        c if han(c) => 0,
        c if katakana(c) => 1,
        c if hiragana(c) => 2,
        _ => 3,
    };
    let mut out = vec![];
    let mut at = 0;
    for run in chars.chunk_by(|a, b| kind(*a) == kind(*b)) {
        let next = chars.get(at + run.len());
        match (kind(run[0]), run.len()) {
            (0, 1) => out.extend(
                next.filter(|c| hiragana(**c))
                    .map(|c| format!("{}{c}", run[0])),
            ),
            (0, _) => out.extend(run.windows(2).map(|w| w.iter().collect())),
            (2, _) if run.len() < chars.len() => {}
            _ => out.push(run.iter().collect()),
        }
        at += run.len();
    }
    out
}

/// Search words of a question, at most 24. Korean and other CJK words need 2 characters, others 3.
pub fn terms(q: &str) -> Vec<String> {
    let lower = q.to_lowercase();
    let mut out: Vec<String> = vec![];
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() || STOPWORDS.contains(&word) {
            continue;
        }
        let words = if word.chars().any(|c| cjk(c) && !hangul(c)) {
            unspaced(word)
        } else {
            vec![stem(word)]
        };
        for w in words {
            let n = w.chars().count();
            let min = if w.chars().any(cjk) { 2 } else { 3 };
            if n >= min && !STOPWORDS.contains(&w.as_str()) && !out.contains(&w) {
                out.push(w);
            }
        }
    }
    out.truncate(24);
    out
}

fn count(hay: &str, needle: &str) -> f64 {
    if needle.is_empty() {
        0.0
    } else {
        hay.matches(needle).count() as f64
    }
}

/// BM25 of one paragraph for the given term frequencies and document frequencies, times how many terms it has.
pub fn bm25(tfs: &[f64], dfs: &[f64], n: f64, len: f64, avg: f64) -> f64 {
    const K1: f64 = 1.2;
    const B: f64 = 0.75;
    let mut score = 0.0;
    let mut have = 0.0;
    for (tf, df) in tfs.iter().zip(dfs) {
        if *tf <= 0.0 {
            continue;
        }
        have += 1.0;
        let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
        score += idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * len / avg.max(1.0)));
    }
    let total = tfs.len().max(1) as f64;
    score * (0.5 + 0.5 * have / total) * (1.0 + have / total)
}

/// The best `limit` paragraphs for `query` in `scopes`.
pub fn search(
    store: &Store,
    query: &str,
    scopes: &[String],
    limit: usize,
) -> (Vec<Hit>, Vec<String>) {
    let terms = terms(query);
    if terms.is_empty() || scopes.is_empty() {
        return (vec![], terms);
    }
    let (n, avg) = store.para_stats(scopes);
    let mut found: HashMap<i64, Hit> = HashMap::new();
    let mut dfs = vec![];
    for t in &terms {
        let (hits, df) = store.candidates(t, scopes, 400);
        dfs.push(df);
        for h in hits {
            found.entry(h.id).or_insert(h);
        }
    }
    let mut hits: Vec<Hit> = found
        .into_values()
        .map(|mut h| {
            let lower = h.text.to_lowercase();
            let tfs: Vec<f64> = terms.iter().map(|t| count(&lower, t)).collect();
            h.score = bm25(&tfs, &dfs, n, lower.chars().count() as f64, avg);
            h
        })
        .filter(|h| h.score > 0.0)
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.id.cmp(&b.id))
    });
    hits.truncate(limit);
    (hits, terms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_words_lose_particles() {
        assert_eq!(
            terms("겨울 패딩 지퍼 불량으로 교환하면 왕복 배송비는 누가 내나요?"),
            ["겨울", "패딩", "지퍼", "불량", "교환", "왕복", "배송비"]
        );
        assert_eq!(
            terms("How do refunds work for coupon orders?"),
            ["refunds", "work", "coupon", "orders"]
        );
        assert_eq!(
            terms("해외 배송 주문도 30일 안 교환이 되나요"),
            ["해외", "배송", "주문", "30일", "교환"]
        );
        assert!(terms("?? !").is_empty());
        assert_eq!(terms("12 345"), ["345"]);
    }

    #[test]
    fn questions_without_spaces_are_cut_into_words() {
        assert_eq!(
            terms("配送が遅れたとき、お客様にはどう対応しますか?"),
            ["配送", "遅れ", "客様", "対応"]
        );
        assert_eq!(
            terms("クーポンを使った注文の返金"),
            ["クーポン", "使っ", "注文", "返金"]
        );
        assert_eq!(
            terms("配送延误时,会送优惠券吗?"),
            [
                "配送", "送延", "延误", "误时", "会送", "送优", "优惠", "惠券", "券吗"
            ]
        );
        assert_eq!(terms("おまけ"), ["おまけ"]);
    }

    #[test]
    fn bm25_prefers_paragraphs_with_more_terms() {
        let one = bm25(&[2.0, 0.0], &[3.0, 3.0], 100.0, 80.0, 80.0);
        let both = bm25(&[1.0, 1.0], &[3.0, 3.0], 100.0, 80.0, 80.0);
        assert!(both > one);
        let rare = bm25(&[1.0], &[1.0], 100.0, 80.0, 80.0);
        let common = bm25(&[1.0], &[60.0], 100.0, 80.0, 80.0);
        assert!(rare > common);
        assert_eq!(bm25(&[0.0], &[1.0], 10.0, 10.0, 10.0), 0.0);
    }
}
