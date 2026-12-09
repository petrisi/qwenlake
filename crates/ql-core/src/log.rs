//! Append-only session log (JSONL) and the projection that turns it into model context.

use chrono::{DateTime, Utc};
use ql_provider::{Message, Role, ToolCall, Usage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum UserSource {
    Typed,
    Queued,
    Voice,
    Job,
    /// A shell command the user ran with `!cmd`; text holds command and output.
    Shell,
    /// A harness-generated hint (e.g. relevant skills); not typed by the user.
    Hint,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Entry {
    SessionStart {
        id: String,
        created_at: DateTime<Utc>,
        cwd: String,
        host: String,
        os: String,
        model: String,
        #[serde(default)]
        metadata: BTreeMap<String, serde_json::Value>,
    },
    User {
        id: String,
        text: String,
        source: UserSource,
        /// Image files attached by the user.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<String>,
    },
    Assistant {
        id: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
        finish_reason: Option<String>,
        #[serde(default)]
        interrupted: bool,
    },
    ToolResult {
        id: String,
        call_id: String,
        name: String,
        output: String,
        is_error: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<String>,
        /// Image files shown to the model (e.g. from `read` on an image).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<String>,
    },
    ContextEdit { id: String, kind: EditKind, targets: Vec<String>, replacement: String },
    Usage { model: String, usage: Usage },
    Note { text: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum EditKind {
    Unload,
    Trim,
    Compact,
}

impl Entry {
    pub fn id(&self) -> Option<&str> {
        match self {
            Entry::SessionStart { id, .. }
            | Entry::User { id, .. }
            | Entry::Assistant { id, .. }
            | Entry::ToolResult { id, .. }
            | Entry::ContextEdit { id, .. } => Some(id),
            _ => None,
        }
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

/// Session log: entries in memory plus an append-only JSONL file.
pub struct SessionLog {
    pub id: String,
    pub entries: Vec<Entry>,
    file: Option<std::fs::File>,
    pub path: Option<PathBuf>,
}

impl SessionLog {
    pub fn in_memory(id: String) -> Self {
        Self { id, entries: vec![], file: None, path: None }
    }

    pub fn create(dir: &std::path::Path, id: String) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let name = format!("{}-{}.jsonl", Utc::now().format("%Y%m%d-%H%M%S"), id);
        let path = dir.join(name);
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        // Verbatim commands and output: readable by the user only (also when sessions_dir is
        // outside qwenlake's private data folder).
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let file = opts.open(&path)?;
        Ok(Self { id, entries: vec![], file: Some(file), path: Some(path) })
    }

    /// Re-open an existing session file for appending, with its entries loaded.
    pub fn open(path: &std::path::Path) -> std::io::Result<Self> {
        let entries = crate::sessions::load_entries(path)?;
        let id = match entries.first() {
            Some(Entry::SessionStart { id, .. }) => id.clone(),
            _ => return Err(std::io::Error::other("not a qwenlake session (missing session_start)")),
        };
        let file = std::fs::OpenOptions::new().append(true).open(path)?;
        Ok(Self { id, entries, file: Some(file), path: Some(path.to_path_buf()) })
    }

    pub fn append(&mut self, e: Entry) {
        if let Some(f) = &mut self.file {
            if let Ok(line) = serde_json::to_string(&e) {
                let _ = writeln!(f, "{line}");
            }
        }
        self.entries.push(e);
    }
}

/// Project log entries into the message list sent to the model.
///
/// - `ContextEdit`s replace targeted entries: the first target gets the replacement text
///   (as a user-visible note), the rest are dropped. (Unload/trim of tool results keep the
///   tool_call_id so the transcript stays valid.)
/// - Every assistant tool call gets exactly one tool result; missing ones become "cancelled".
pub fn project(entries: &[Entry], system_prompt: &str) -> Vec<Message> {
    let view = crate::compact::View::of(entries);
    let (replaced, dropped) = (&view.replaced, &view.dropped);

    let mut out = vec![Message::system(system_prompt)];
    let mut tool_images: Vec<String> = vec![];
    let mut pending: Vec<String> = vec![]; // tool call ids awaiting results

    let flush_pending = |out: &mut Vec<Message>, pending: &mut Vec<String>| {
        for id in pending.drain(..) {
            out.push(Message::tool_result(id, "[cancelled by user before completion]"));
        }
    };

    for e in entries {
        let id = e.id().unwrap_or("");
        if let Some(summary) = view.anchors.get(id) {
            flush_pending(&mut out, &mut pending);
            out.push(Message::user(*summary));
            continue;
        }
        if dropped.contains(id) {
            continue;
        }
        let repl = replaced.get(id).copied();
        match e {
            Entry::User { text, images, .. } => {
                flush_pending(&mut out, &mut pending);
                let mut m = Message::user(repl.unwrap_or(text));
                m.images = images.clone();
                out.push(m);
            }
            Entry::Assistant { reasoning, text, tool_calls, .. } => {
                flush_pending(&mut out, &mut pending);
                if let Some(r) = repl {
                    out.push(Message::plain(Role::Assistant, r));
                    continue;
                }
                pending = tool_calls.iter().map(|c| c.id.clone()).collect();
                out.push(Message {
                    role: Role::Assistant,
                    content: text.clone(),
                    reasoning: reasoning.clone(),
                    tool_calls: tool_calls.clone(),
                    tool_call_id: None,
                    images: vec![],
                });
            }
            Entry::ToolResult { call_id, output, images, .. } => {
                if let Some(pos) = pending.iter().position(|p| p == call_id) {
                    pending.remove(pos);
                    out.push(Message::tool_result(call_id.clone(), repl.unwrap_or(output)));
                    // Tool messages are text-only: images follow the whole batch of results
                    // as one user message (paths; turned into image parts when requesting).
                    if repl.is_none() {
                        tool_images.extend(images.iter().cloned());
                    }
                    if pending.is_empty() && !tool_images.is_empty() {
                        let names: Vec<String> = tool_images.iter().map(|p| crate::vision::display_name(p)).collect();
                        let mut m = Message::user(format!("[images returned by the tools above, as they were when viewed: {}]", names.join(", ")));
                        m.images = std::mem::take(&mut tool_images);
                        out.push(m);
                    }
                }
            }
            _ => {}
        }
    }
    flush_pending(&mut out, &mut pending);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asst(id: &str, calls: &[&str]) -> Entry {
        Entry::Assistant {
            id: id.into(),
            model: "m".into(),
            reasoning: None,
            text: "".into(),
            tool_calls: calls.iter().map(|c| ToolCall { id: c.to_string(), name: "shell".into(), arguments: "{}".into() }).collect(),
            finish_reason: None,
            interrupted: false,
        }
    }

    #[test]
    fn missing_tool_results_become_cancelled() {
        let entries = vec![
            Entry::User { id: "u1".into(), text: "hi".into(), source: UserSource::Typed, images: vec![] },
            asst("a1", &["c1", "c2"]),
            Entry::ToolResult { id: "t1".into(), call_id: "c1".into(), name: "shell".into(), output: "ok".into(), is_error: false, diff: None , images: vec![]},
            Entry::User { id: "u2".into(), text: "next".into(), source: UserSource::Queued, images: vec![] },
        ];
        let m = project(&entries, "sys");
        let roles: Vec<Role> = m.iter().map(|m| m.role).collect();
        assert_eq!(roles, vec![Role::System, Role::User, Role::Assistant, Role::Tool, Role::Tool, Role::User]);
        assert!(m[4].content.contains("cancelled"));
        assert_eq!(m[4].tool_call_id.as_deref(), Some("c2"));
    }

    #[test]
    fn context_edit_replaces_tool_output() {
        let entries = vec![
            Entry::User { id: "u1".into(), text: "load skill".into(), source: UserSource::Typed, images: vec![] },
            asst("a1", &["c1"]),
            Entry::ToolResult { id: "t1".into(), call_id: "c1".into(), name: "skill".into(), output: "HUGE SKILL".into(), is_error: false, diff: None , images: vec![]},
            Entry::ContextEdit { id: "e1".into(), kind: EditKind::Unload, targets: vec!["t1".into()], replacement: "[skill unloaded]".into() },
        ];
        let m = project(&entries, "sys");
        assert_eq!(m[3].content, "[skill unloaded]");
    }

    #[test]
    fn entries_roundtrip_json() {
        let e = Entry::User { id: "u".into(), text: "x".into(), source: UserSource::Queued, images: vec![] };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"type\":\"user\""));
        assert_eq!(serde_json::from_str::<Entry>(&s).unwrap(), e);
    }

    #[cfg(unix)]
    #[test]
    fn session_log_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ql-logperm-{}", super::new_id()));
        let log = super::SessionLog::create(&dir, "t".into()).unwrap();
        let mode = std::fs::metadata(log.path.as_ref().unwrap()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "mode {mode:o}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
