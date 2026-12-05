//! Proposed learnings: facts from the "Learned" section of session digests, offered to the user
//! for one-step acceptance. Nothing is recorded without the user's choice. Reviewed proposals are
//! listed in `<knowledge>/learnings-reviewed.txt` (synced with the knowledge repo, so a proposal
//! is not offered again on another machine).

use crate::files::{self, Digest, LearningMeta, RecordedOn};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Only digests written in the last this-many days are mined.
pub const MAX_AGE_DAYS: i64 = 30;

#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    /// Stable short id (session + fact).
    pub key: String,
    pub session: String,
    pub digest_title: String,
    pub subjects: Vec<String>,
    pub fact: String,
    /// Id of an existing learning that says much the same thing.
    pub similar: Option<String>,
    digest_path: PathBuf,
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn reviewed_path(knowledge: &Path) -> PathBuf {
    knowledge.join("learnings-reviewed.txt")
}

fn reviewed(knowledge: &Path) -> HashSet<String> {
    std::fs::read_to_string(reviewed_path(knowledge)).unwrap_or_default().lines().filter_map(|l| l.split_whitespace().next().map(String::from)).collect()
}

/// Bullets of the digest's "## Learned" section. `- [subj, subj] fact` sets subjects explicitly;
/// otherwise digest tags mentioned in the fact (or the first two tags) are used.
pub fn from_digest(d: &Digest) -> Vec<Proposal> {
    let mut out = vec![];
    let mut in_learned = false;
    let mut cur: Option<String> = None;
    let mut bullets = vec![];
    for line in d.body.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("## ") {
            in_learned = h.trim().eq_ignore_ascii_case("learned");
            if let Some(c) = cur.take() {
                bullets.push(c);
            }
            continue;
        }
        if !in_learned {
            continue;
        }
        if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            if let Some(c) = cur.replace(b.trim().to_string()) {
                bullets.push(c);
            }
        } else if !t.is_empty() {
            match cur.as_mut() {
                Some(c) => {
                    c.push(' ');
                    c.push_str(t);
                }
                None => cur = Some(t.to_string()), // prose paragraph: one fact
            }
        }
    }
    if let Some(c) = cur {
        bullets.push(c);
    }
    for b in bullets {
        let (mut subjects, fact) = match b.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((s, f)) => (s.split(',').map(|x| x.trim().trim_matches('`').to_lowercase()).filter(|x| !x.is_empty()).collect::<Vec<_>>(), f.trim().to_string()),
            None => (vec![], b.clone()),
        };
        let fact = fact.trim_start_matches(['-', ':', ' ']).trim().to_string();
        if fact.chars().count() < 20 || fact.eq_ignore_ascii_case("none") || fact.to_lowercase().starts_with("none") {
            continue;
        }
        if subjects.is_empty() {
            let lower = fact.to_lowercase();
            subjects = d.meta.tags.iter().filter(|t| lower.contains(t.as_str())).take(4).cloned().collect();
            if subjects.is_empty() {
                subjects = d.meta.tags.iter().take(2).cloned().collect();
            }
        }
        let fact = crate::redact::redact(&fact);
        let key = format!("{:08x}", fnv(&format!("{}\n{}", d.meta.session, fact)) & 0xffff_ffff);
        out.push(Proposal { key, session: d.meta.session.clone(), digest_title: d.meta.title.clone(), subjects, fact, similar: None, digest_path: d.path.clone() });
    }
    out
}

fn words(s: &str) -> HashSet<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.' && c != '/').filter(|w| w.len() > 2).map(String::from).collect()
}

/// Unreviewed proposals from recent digests, newest first, each checked against existing learnings.
pub fn pending(knowledge: &Path) -> Vec<Proposal> {
    let done = reviewed(knowledge);
    let cutoff = chrono::Utc::now() - chrono::Duration::days(MAX_AGE_DAYS);
    let existing: Vec<(String, HashSet<String>)> = files::learning_files(knowledge).iter().filter_map(|p| files::read_learning(p)).map(|l| (l.meta.id, words(&l.fact))).collect();
    let mut out: Vec<Proposal> = vec![];
    for p in files::digest_files(knowledge).into_iter().rev() {
        let Some(d) = files::read_digest(&p) else { continue };
        let recent = chrono::DateTime::parse_from_rfc3339(&d.meta.written).map(|t| t > cutoff).unwrap_or(false);
        if !recent {
            continue;
        }
        for mut pr in from_digest(&d) {
            if done.contains(&pr.key) || out.iter().any(|o| o.key == pr.key) {
                continue;
            }
            let w = words(&pr.fact);
            pr.similar = existing
                .iter()
                .map(|(id, e)| (id, w.intersection(e).count() as f32 / w.union(e).count().max(1) as f32))
                .filter(|(_, j)| *j >= 0.5)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(id, _)| id.clone());
            out.push(pr);
        }
    }
    out
}

/// Record proposals as reviewed (accepted or dismissed). Returns the file for syncing.
pub fn mark_reviewed(knowledge: &Path, items: &[(&Proposal, bool)]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let path = reviewed_path(knowledge);
    std::fs::create_dir_all(knowledge)?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
    for (p, accepted) in items {
        writeln!(f, "{} {} {}", p.key, if *accepted { "accepted" } else { "dismissed" }, p.session)?;
    }
    Ok(path)
}

/// Write a proposal as a learning, with provenance from its digest.
pub fn accept(knowledge: &Path, p: &Proposal) -> std::io::Result<PathBuf> {
    let d = files::read_digest(&p.digest_path);
    let meta = d.map(|d| d.meta).unwrap_or_default();
    let lm = LearningMeta {
        id: files::new_learning_id(&p.subjects, &p.fact),
        subjects: p.subjects.clone(),
        scope: "general".into(),
        host: None,
        project: None,
        recorded_on: RecordedOn { host: meta.host, os: String::new(), session: p.session.clone(), at: meta.written, model: meta.model, project: meta.project },
        verified_at: meta.started.get(..10).unwrap_or("").to_string(),
    };
    files::write_learning(knowledge, &lm, &p.fact)
}

/// Accept the `accept` keys and dismiss the `dismiss` keys; returns the files written (for sync).
pub fn apply(knowledge: &Path, all: &[Proposal], accept_keys: &[String], dismiss_keys: &[String]) -> std::io::Result<Vec<PathBuf>> {
    let mut written = vec![];
    let mut marks = vec![];
    for p in all {
        if accept_keys.contains(&p.key) {
            written.push(accept(knowledge, p)?);
            marks.push((p, true));
        } else if dismiss_keys.contains(&p.key) {
            marks.push((p, false));
        }
    }
    if !marks.is_empty() {
        written.push(mark_reviewed(knowledge, &marks)?);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::DigestMeta;

    #[test]
    fn proposals_from_digest_accept_and_dismiss() {
        let k = std::env::temp_dir().join(format!("ql-prop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&k);
        let meta = DigestMeta {
            session: "s1".into(),
            title: "Fix NFS".into(),
            tags: vec!["nfs".into(), "nas01".into()],
            project: "p".into(),
            host: "ws".into(),
            started: "2026-12-05T10:00:00Z".into(),
            written: chrono::Utc::now().to_rfc3339(),
            model: "m".into(),
            ..Default::default()
        };
        let body = "## Goal\nfix\n## Learned\n- [nas01, nfs] Exports on nas01 live in /etc/exports.d, not /etc/exports.\n- Stale nfs handles need a lazy unmount\n  before remounting.\n- none\n## Dead ends\n- not a fact here";
        files::write_digest(&k, &meta, body).unwrap();
        let p = pending(&k);
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(p[0].subjects, vec!["nas01", "nfs"]);
        assert_eq!(p[1].subjects, vec!["nfs"]);
        assert!(p[1].fact.ends_with("before remounting."));
        apply(&k, &p, &[p[0].key.clone()], &[p[1].key.clone()]).unwrap();
        assert!(pending(&k).is_empty());
        let l = files::read_learning(&files::learning_files(&k)[0]).unwrap();
        assert_eq!(l.meta.recorded_on.session, "s1");
        // a later digest repeating the fact is flagged as similar
        let meta2 = DigestMeta { session: "s2".into(), ..meta };
        files::write_digest(&k, &meta2, "## Goal\nx\n## Learned\n- [nfs] Exports on nas01 live in /etc/exports.d, not in /etc/exports.").unwrap();
        let p2 = pending(&k);
        assert_eq!(p2.len(), 1);
        assert_eq!(p2[0].similar.as_deref(), Some(l.meta.id.as_str()));
        let _ = std::fs::remove_dir_all(&k);
    }
}
