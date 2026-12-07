//! Skill hints at turn start: decide which skills (if any) to suggest for a user message.
//!
//! Short or generic messages ("apply it", "commit and push", "run security upgrades") score
//! 0.72-0.79 cosine similarity against broad skill descriptions, as high as some real matches. So
//! a score threshold alone cannot separate them (eval: `qwenlake eval hints`). Rules:
//! 1. A skill named in the message is always suggested.
//! 2. Messages with fewer than `min_words` content words get no score-based hint.
//! 3. With embeddings, the best skill must beat the best of a set of *generic task* sentences
//!    (work that needs no skill) by `margin`, and reach `min_similarity`.
//! 4. One suggestion, a second only when it is nearly as strong as the first.

use ql_skills::{Library, Mode};

/// Everyday requests that need no skill. A skill is hinted only if it matches the message
/// clearly better than all of these.
pub const GENERIC_TASKS: &[&str] = &[
    "run a shell command",
    "commit the changes and push them",
    "write a report into the project folder",
    "fix this bug in the code",
    "explain how this code works",
    "continue with the plan as proposed",
    "yes, apply the change",
    "summarize what you did",
    "check the health of this computer",
    "install updates and security patches",
    "change a firewall rule",
    "edit the configuration file",
    "list the files in this directory",
    "what is the time and date",
    "answer a general knowledge question",
    "refactor this function",
    "add a feature to the program",
    "review my changes",
    "set the git identity and publish the repository",
    "look at the photo I attached and tell me what it shows",
    "list the tools and skills you have",
    "run the tests and fix the failures",
    "run a long task in the background",
    "delete a folder and everything in it",
    "clean up old files to free some space",
    "copy or move these files to another folder",
];

#[derive(Debug, Clone, Copy)]
pub struct HintConfig {
    /// Cosine similarity the best skill must reach (embedding search).
    pub min_similarity: f32,
    /// How much the best skill must beat the best generic task sentence.
    pub margin: f32,
    /// Content words needed for a score-based hint.
    pub min_words: usize,
    /// BM25 score needed when no embeddings are available.
    pub min_bm25: f32,
}

impl Default for HintConfig {
    fn default() -> Self {
        Self { min_similarity: 0.74, margin: 0.02, min_words: 3, min_bm25: 8.0 }
    }
}

/// Why a hint was (not) given; for the eval.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    Named,
    Score { best: f32, generic: f32 },
    TooShort,
    BelowThreshold { best: f32, generic: f32 },
    Nothing,
}

const STOP: &[&str] = &[
    "the", "and", "for", "you", "your", "with", "this", "that", "from", "into", "are", "was", "can", "will", "please", "let", "lets", "now", "then", "them",
    "it's", "its", "our", "out", "all", "any", "but", "not", "have", "has", "had", "use", "make", "get", "also", "just", "what", "how", "why", "when",
];

/// Words of 3+ letters that carry meaning (not stop words).
pub fn content_words(text: &str) -> usize {
    text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '\'')
        .map(|w| w.trim_matches(|c: char| c == '-' || c == '\'').to_lowercase())
        .filter(|w| w.chars().count() >= 3 && !STOP.contains(&w.as_str()))
        .count()
}

/// Skills whose name appears in the message ("image-processing", "the tui-testing skill").
pub fn named_skills(lib: &Library, text: &str) -> Vec<String> {
    let t = text.to_lowercase();
    let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric() && c != '-').filter(|w| !w.is_empty()).collect();
    let mut out = vec![];
    for s in &lib.skills {
        let spaced = s.name.replace('-', " ");
        let hit = words.contains(&s.name.as_str()) || (spaced != s.name && t.contains(&format!("{spaced} skill")));
        if hit {
            out.push(s.name.clone());
        }
    }
    out
}

fn cos(a: &[f32], b: &[f32]) -> f32 {
    let (mut d, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        d += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 { 0.0 } else { d / (na.sqrt() * nb.sqrt()) }
}

/// Skill names to suggest for `text`, best first, excluding `loaded`.
/// `qvec` is the message embedding, `generic` the embeddings of [`GENERIC_TASKS`] (same model).
pub fn select(lib: &Library, text: &str, qvec: Option<&[f32]>, generic: &[Vec<f32>], loaded: &[String], keyword_weight: f32, cfg: &HintConfig) -> (Vec<String>, Reason) {
    let named: Vec<String> = named_skills(lib, text).into_iter().filter(|n| !loaded.contains(n)).take(2).collect();
    if !named.is_empty() {
        return (named, Reason::Named);
    }
    if content_words(text) < cfg.min_words {
        return (vec![], Reason::TooShort);
    }
    let q: String = text.chars().take(600).collect();
    match qvec.filter(|_| lib.has_vectors()) {
        Some(v) => {
            let found = lib.search_with(&q, Mode::Weighted(keyword_weight), Some(v), None, 3);
            let found: Vec<_> = found.into_iter().filter(|(_, s)| !loaded.contains(&s.name)).collect();
            let Some((best_hit, best)) = found.first() else { return (vec![], Reason::Nothing) };
            let g = generic.iter().map(|a| cos(v, a)).fold(0.0f32, f32::max);
            let b = best_hit.score;
            if b < cfg.min_similarity || b < g + cfg.margin {
                return (vec![], Reason::BelowThreshold { best: b, generic: g });
            }
            let mut out = vec![best.name.clone()];
            if let Some((h2, s2)) = found.get(1)
                && h2.score >= b - 0.02
                && h2.score >= g + cfg.margin
            {
                out.push(s2.name.clone());
            }
            (out, Reason::Score { best: b, generic: g })
        }
        None => {
            let found = lib.search(&q, 3);
            match found.into_iter().find(|(_, s)| !loaded.contains(&s.name)) {
                Some((h, s)) if h.score >= cfg.min_bm25 => (vec![s.name.clone()], Reason::Score { best: h.score, generic: 0.0 }),
                Some((h, _)) => (vec![], Reason::BelowThreshold { best: h.score, generic: 0.0 }),
                None => (vec![], Reason::Nothing),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_messages_and_named_skills() {
        assert_eq!(content_words("apply it"), 1);
        assert_eq!(content_words("proceed as proposed"), 2);
        assert!(content_words("resize all images in this folder to 1600 px wide") >= 4);
        let lib = Library::load(ql_skills::builtin::BUILTIN, &[]);
        assert_eq!(named_skills(&lib, "Review and test the web-search skill, write a report"), vec!["web-search"]);
        assert_eq!(named_skills(&lib, "load the web search skill"), vec!["web-search"]);
        assert!(named_skills(&lib, "search the web for news").is_empty(), "plain words are not a skill name");
        let (names, why) = select(&lib, "test the image-generation skill", None, &[], &[], 0.5, &HintConfig::default());
        assert_eq!((names, why), (vec!["image-generation".to_string()], Reason::Named));
        let (names, why) = select(&lib, "apply it", None, &[], &[], 0.5, &HintConfig::default());
        assert!(names.is_empty() && why == Reason::TooShort);
    }
}
