//! Finding, listing and loading saved sessions.

use crate::log::Entry;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct SessionSummary {
    pub id: String,
    pub path: PathBuf,
    pub cwd: String,
    pub model: String,
    pub created: String,
    pub modified: SystemTime,
    pub first_user: String,
    pub turns: usize,
    pub agent_name: Option<String>,
    /// "subagent" for sessions run by the agent tool.
    pub role: Option<String>,
    pub project: String,
}

pub fn load_entries(path: &Path) -> std::io::Result<Vec<Entry>> {
    Ok(parse_entries(&std::fs::read(path)?))
}

/// Skips unparseable lines (e.g. a torn write, possibly cut inside a character) instead of
/// failing the whole session.
pub fn parse_entries(log: &[u8]) -> Vec<Entry> {
    log.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect()
}

pub fn summarize(path: &Path) -> Option<SessionSummary> {
    let entries = load_entries(path).ok()?;
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let Some(Entry::SessionStart { id, created_at, cwd, model, metadata, .. }) = entries.first() else { return None };
    let users: Vec<&String> = entries.iter().filter_map(|e| if let Entry::User { text, .. } = e { Some(text) } else { None }).collect();
    Some(SessionSummary {
        id: id.clone(),
        path: path.to_path_buf(),
        cwd: cwd.clone(),
        model: model.clone(),
        created: created_at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
        modified,
        first_user: users.first().map(|s| s.replace('\n', " ")).unwrap_or_default(),
        turns: users.len(),
        agent_name: metadata.get("agent_name").and_then(|v| v.as_str()).map(String::from),
        role: metadata.get("role").and_then(|v| v.as_str()).map(String::from),
        project: metadata.get("project").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| cwd.clone()),
    })
}

impl SessionSummary {
    /// A subagent's own log (role=subagent): not a conversation to continue or list by default.
    pub fn is_subagent(&self) -> bool {
        self.role.as_deref() == Some("subagent")
    }
}

/// All sessions in `dir`, most recently modified first. Sessions without user turns are skipped.
pub fn list(dir: &Path) -> Vec<SessionSummary> {
    let mut v: Vec<SessionSummary> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|p| summarize(&p))
        .filter(|s| s.turns > 0)
        .collect();
    v.sort_by(|a, b| b.modified.cmp(&a.modified));
    v
}

/// Latest session started in `cwd` (`-c`), not counting subagents' logs: a subagent that ran
/// last would otherwise be "continued" instead of the user's conversation.
pub fn latest_for_cwd(dir: &Path, cwd: &Path) -> Option<SessionSummary> {
    let cwd = cwd.display().to_string();
    list(dir).into_iter().find(|s| s.cwd == cwd && !s.is_subagent())
}

/// Session whose id starts with `prefix` (must be unambiguous). Subagents' logs included: an
/// explicit id may name one.
pub fn find(dir: &Path, prefix: &str) -> Result<SessionSummary, String> {
    let m: Vec<SessionSummary> = list(dir).into_iter().filter(|s| s.id.starts_with(prefix)).collect();
    match m.len() {
        0 => Err(format!("no session with id starting `{prefix}`")),
        1 => Ok(m.into_iter().next().unwrap()),
        n => Err(format!("`{prefix}` matches {n} sessions; use more characters")),
    }
}
