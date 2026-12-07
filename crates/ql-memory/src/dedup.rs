//! Near-duplicate check for learnings: compares what two facts say, not their boilerplate.
//!
//! Facts written by agents share a lot of wording that says nothing about the fact itself:
//! versions ("qwenlake 0.1.0"), dates, commit hashes, "verified on <host>". A keyword search over
//! that flagged distinct facts about one tool as duplicates. Both measures here first remove it:
//! word overlap (Jaccard) without a model, cosine similarity of embeddings with one (callers embed
//! `clean()` text). Thresholds are tuned with `qwenlake eval dedup`.

use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;

/// Word-overlap threshold (no embedding model).
pub const JACCARD_MIN: f32 = 0.30;
/// Cosine threshold with the embedding model.
pub const COSINE_MIN: f32 = 0.89;

const FILLER: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "to", "in", "on", "at", "for", "with", "by", "from", "is", "are", "was", "were", "be", "it", "its", "this", "that",
    "as", "so", "not", "no", "but", "if", "then", "than", "when", "via", "e.g", "eg", "i.e", "ie", "verified", "tested", "seen", "checked", "confirmed", "note",
];

fn patterns() -> &'static [Regex] {
    static P: OnceLock<Vec<Regex>> = OnceLock::new();
    P.get_or_init(|| {
        [
            r"\b\d{4}-\d{2}-\d{2}(?:[T ][0-9:]+Z?)?\b", // dates, timestamps
            r"\b[0-9a-f]{7,40}\b",                       // commit hashes
            r"\bv?\d+(?:\.\d+){1,3}(?:[-+][0-9a-z.]+)?\b", // versions (also IPs: facts about different IPs differ elsewhere too)
        ]
        .iter()
        .map(|r| Regex::new(r).expect("valid dedup regex"))
        .collect()
    })
}

/// The fact without dates, versions and hashes, lower-case.
pub fn clean(fact: &str) -> String {
    let mut s = fact.to_lowercase();
    for re in patterns() {
        s = re.replace_all(&s, " ").into_owned();
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Content words of the cleaned fact (no filler, 2+ characters).
pub fn words(fact: &str) -> HashSet<String> {
    clean(fact)
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|w| w.trim_matches('-').to_string())
        .filter(|w| w.chars().count() >= 2 && !FILLER.contains(&w.as_str()))
        .collect()
}

/// Share of content words the two facts have in common (0..1).
pub fn jaccard(a: &str, b: &str) -> f32 {
    let (x, y) = (words(a), words(b));
    let union = x.union(&y).count();
    if union == 0 { 0.0 } else { x.intersection(&y).count() as f32 / union as f32 }
}

/// Existing facts that restate `fact`, best first, with their score: cosine of embeddings when
/// `vectors` (new fact, existing facts; embeddings of `clean()` text) are given, else word overlap.
/// Subjects are not compared: the same fact filed under another subject is still a duplicate.
pub fn find_similar(fact: &str, existing: &[String], vectors: Option<(&[f32], &[Vec<f32>])>) -> Vec<(usize, f32)> {
    let mut out: Vec<(usize, f32)> = match vectors {
        Some((v, ev)) => ev.iter().enumerate().map(|(i, e)| (i, cosine(v, e))).filter(|(_, s)| *s >= COSINE_MIN).collect(),
        None => existing.iter().enumerate().map(|(i, e)| (i, jaccard(fact, e))).filter(|(_, s)| *s >= JACCARD_MIN).collect(),
    };
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut d, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        d += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 { 0.0 } else { d / (na.sqrt() * nb.sqrt()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boilerplate_is_ignored() {
        assert_eq!(clean("qwenlake 0.1.0 (b78618c) bug, verified 2026-12-06: X"), "qwenlake ( ) bug, verified : x");
        let a = "qwenlake 0.1.0 (b78618c), verified 2026-12-06 on devbox: QWENLAKE_SESSION_ID is process-global.";
        let b = "qwenlake 0.1.0 exposes QWENLAKE_API_KEY to every shell tool call (seen on devbox 2026-12-06).";
        assert!(jaccard(a, b) < JACCARD_MIN, "{}", jaccard(a, b));
        let c = "The shell tool's output is capped at 30000 characters, keeping the head and the tail.";
        assert!(jaccard(c, c) > 0.99);
        // without a model: the restatement is found, the distinct facts are not
        let existing = vec![a.to_string(), b.to_string(), c.to_string()];
        let found = find_similar("Shell tool output is capped at 30000 characters; the head and the tail are kept.", &existing, None);
        assert_eq!(found.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![2]);
    }
}
