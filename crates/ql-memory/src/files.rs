//! Digest and learning files: markdown with YAML frontmatter, one per session / one per fact.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---")?;
    let rest = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n'))?;
    let end = rest.find("\n---")?;
    let body = rest[end + 4..].trim_start_matches(['-']).trim_start_matches(['\r', '\n']);
    Some((&rest[..end], body))
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

// ------------------------------------------------------------------ digests

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DigestMeta {
    pub session: String,
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub project: String,
    #[serde(default)]
    pub cwd: String,
    pub host: String,
    /// Session start (RFC 3339).
    pub started: String,
    /// When this digest was written (RFC 3339).
    pub written: String,
    pub model: String,
    /// Number of user+assistant entries covered; re-digest when the session grew.
    pub covered: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Digest {
    pub meta: DigestMeta,
    pub body: String,
    pub path: PathBuf,
}

pub fn digest_path(knowledge: &Path, session: &str, started: &str) -> PathBuf {
    let date = started.get(..10).unwrap_or("0000-00-00");
    let (y, m) = (date.get(..4).unwrap_or("0000"), date.get(5..7).unwrap_or("00"));
    knowledge.join("digests").join(y).join(m).join(format!("{date}-{session}.md"))
}

pub fn write_digest(knowledge: &Path, meta: &DigestMeta, body: &str) -> std::io::Result<PathBuf> {
    let path = digest_path(knowledge, &meta.session, &meta.started);
    let yaml = serde_yaml_ng::to_string(meta).map_err(std::io::Error::other)?;
    write_atomic(&path, &format!("---\n{}---\n\n{}\n", yaml, body.trim()))?;
    Ok(path)
}

pub fn read_digest(path: &Path) -> Option<Digest> {
    let text = std::fs::read_to_string(path).ok()?;
    let (yaml, body) = split_frontmatter(&text)?;
    let meta: DigestMeta = serde_yaml_ng::from_str(yaml).ok()?;
    Some(Digest { meta, body: body.to_string(), path: path.to_path_buf() })
}

/// All digest files under `<knowledge>/digests`.
pub fn digest_files(knowledge: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    fn walk(d: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 3 {
                walk(&p, out, depth + 1);
            } else if p.extension().is_some_and(|x| x == "md") {
                out.push(p);
            }
        }
    }
    walk(&knowledge.join("digests"), &mut out, 0);
    out.sort();
    out
}

pub fn find_digest(knowledge: &Path, session: &str) -> Option<Digest> {
    digest_files(knowledge)
        .into_iter()
        .find(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().ends_with(session)))
        .and_then(|p| read_digest(&p))
}

// ------------------------------------------------------------------ learnings

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct RecordedOn {
    pub host: String,
    pub os: String,
    #[serde(default)]
    pub session: String,
    pub at: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub project: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct LearningMeta {
    pub id: String,
    /// What the fact is about: hosts, services, tools, projects.
    pub subjects: Vec<String>,
    /// general | host | project
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub recorded_on: RecordedOn,
    pub verified_at: String,
}

#[derive(Debug, Clone)]
pub struct Learning {
    pub meta: LearningMeta,
    pub fact: String,
    pub path: PathBuf,
}

pub fn learning_files(knowledge: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(knowledge.join("learnings"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    v.sort();
    v
}

pub fn read_learning(path: &Path) -> Option<Learning> {
    let text = std::fs::read_to_string(path).ok()?;
    let (yaml, body) = split_frontmatter(&text)?;
    let meta: LearningMeta = serde_yaml_ng::from_str(yaml).ok()?;
    Some(Learning { meta, fact: body.trim().to_string(), path: path.to_path_buf() })
}

pub fn write_learning(knowledge: &Path, meta: &LearningMeta, fact: &str) -> std::io::Result<PathBuf> {
    let path = knowledge.join("learnings").join(format!("{}.md", meta.id));
    let yaml = serde_yaml_ng::to_string(meta).map_err(std::io::Error::other)?;
    write_atomic(&path, &format!("---\n{}---\n\n{}\n", yaml, fact.trim()))?;
    Ok(path)
}

pub fn find_learning(knowledge: &Path, id: &str) -> Option<Learning> {
    let exact = knowledge.join("learnings").join(format!("{id}.md"));
    if exact.exists() {
        return read_learning(&exact);
    }
    let matches: Vec<PathBuf> = learning_files(knowledge).into_iter().filter(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().starts_with(id))).collect();
    if matches.len() == 1 { read_learning(&matches[0]) } else { None }
}

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

pub fn new_learning_id(subjects: &[String], fact: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    fact.hash(&mut h);
    chrono::Utc::now().timestamp_nanos_opt().hash(&mut h);
    let base = subjects.first().map(|s| slug(s)).filter(|s| !s.is_empty()).unwrap_or_else(|| "fact".into());
    format!("{base}-{:06x}", h.finish() & 0xff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_and_learning_roundtrip() {
        let k = std::env::temp_dir().join(format!("ql-know-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&k);
        let meta = DigestMeta {
            session: "abc123".into(),
            title: "Fix NFS".into(),
            tags: vec!["nfs".into()],
            project: "github.com/x/nas".into(),
            host: "h".into(),
            started: "2026-12-05T10:00:00Z".into(),
            written: "2026-12-05T11:00:00Z".into(),
            model: "m".into(),
            covered: 7,
            ..Default::default()
        };
        let p = write_digest(&k, &meta, "## Goal\nx").unwrap();
        assert!(p.ends_with("digests/2026/12/2026-12-05-abc123.md"));
        let d = find_digest(&k, "abc123").unwrap();
        assert_eq!(d.meta.covered, 7);
        assert!(d.body.starts_with("## Goal"));

        let subjects = vec!["nas01".to_string(), "nfs".to_string()];
        let lm = LearningMeta { id: new_learning_id(&subjects, "f"), subjects, scope: "host".into(), host: Some("nas01".into()), verified_at: "2026-12-05".into(), ..Default::default() };
        write_learning(&k, &lm, "Exports live in /etc/exports.d.").unwrap();
        let l = find_learning(&k, &lm.id[..8]).unwrap();
        assert_eq!(l.meta, lm);
        assert_eq!(l.fact, "Exports live in /etc/exports.d.");
        assert_eq!(slug("NAS01 / NFS exports!"), "nas01-nfs-exports");
        let _ = std::fs::remove_dir_all(&k);
    }
}
