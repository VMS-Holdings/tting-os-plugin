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

/// Search words of a question, at most 12. Korean and other CJK words need 2 characters, others 3.
pub fn terms(q: &str) -> Vec<String> {
    let lower = q.to_lowercase();
    let mut out: Vec<String> = vec![];
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() || STOPWORDS.contains(&word) {
            continue;
        }
        let w = stem(word);
        let n = w.chars().count();
        let min = if w.chars().any(cjk) { 2 } else { 3 };
        if n < min
            || STOPWORDS.contains(&w.as_str())
            || w.chars().all(|c| c.is_ascii_digit()) && n < 2
        {
            continue;
        }
        if !out.contains(&w) {
            out.push(w);
        }
        if out.len() >= 12 {
            break;
        }
    }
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
