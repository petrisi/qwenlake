//! Append-only session log (JSONL) and the projection that turns it into model context.

use chrono::{DateTime, Utc};
use ql_provider::{Message, Role, ToolCall, Usage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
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
        /// When the reply finished (absent in logs before 0.1.4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ts: Option<DateTime<Utc>>,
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
    /// The model unloaded a skill; its text stays in the context until an unload is worth a
    /// cache break (then a `ContextEdit { kind: Unload }` follows). Older qwenlake versions skip
    /// this line, which only loses the pending unload.
    UnloadRequested {
        id: String,
        name: String,
        /// The skill's load result (the entry the later edit replaces).
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// The skill was loaded again while its unload was pending: the unload is cancelled.
    UnloadCancelled { name: String },
    Usage {
        model: String,
        usage: Usage,
        /// When the response arrived (absent in logs before 0.1.4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ts: Option<DateTime<Utc>>,
        /// Cached prompt tokens qwenlake expected for this request (the previous request's prompt
        /// while the cache should be warm, else 0): compare with `usage.cached_tokens`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_cached: Option<u64>,
    },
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
            | Entry::ContextEdit { id, .. }
            | Entry::UnloadRequested { id, .. } => Some(id),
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
    file: Option<Box<dyn Write + Send + Sync>>,
    pub path: Option<PathBuf>,
    /// Lines not written yet because saving failed; tried again with the next entry.
    unsaved: VecDeque<String>,
    /// A failed write may have left part of a line: start the next one on a new line.
    torn: bool,
}

/// What changed about saving the session with an `append` (nothing, normally).
#[derive(Debug)]
pub enum SaveChange {
    /// Saving started to fail. Reported once, not for every entry.
    Failed(std::io::Error),
    /// Saving works again, and everything held back was written.
    Recovered,
}

impl SessionLog {
    pub fn in_memory(id: String) -> Self {
        Self { id, entries: vec![], file: None, path: None, unsaved: VecDeque::new(), torn: false }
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
        Ok(Self { id, entries: vec![], file: Some(Box::new(file)), path: Some(path), unsaved: VecDeque::new(), torn: false })
    }

    /// Re-open an existing session file for appending, with its entries loaded.
    pub fn open(path: &std::path::Path) -> std::io::Result<Self> {
        let entries = crate::sessions::load_entries(path)?;
        let id = match entries.first() {
            Some(Entry::SessionStart { id, .. }) => id.clone(),
            _ => return Err(std::io::Error::other("not a qwenlake session (missing session_start)")),
        };
        let mut file = std::fs::OpenOptions::new().read(true).append(true).open(path)?;
        // A crash can leave the last line without its end. Finish it, or the next entry would be
        // glued to it and both lost. A complete entry is kept; a torn one is skipped by readers.
        let mut last = [0u8; 1];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            file.write_all(b"\n")?;
        }
        Ok(Self { id, entries, file: Some(Box::new(file)), path: Some(path.to_path_buf()), unsaved: VecDeque::new(), torn: false })
    }

    /// Add an entry and save it. The entry is always kept in memory; if it can't be saved, it is
    /// held back and tried again with the next one.
    pub fn append(&mut self, e: Entry) -> Option<SaveChange> {
        let mut change = None;
        if self.file.is_some()
            && let Ok(line) = serde_json::to_string(&e)
        {
            let failing = !self.unsaved.is_empty();
            self.unsaved.push_back(line);
            change = match self.write_unsaved() {
                Err(e) if !failing => Some(SaveChange::Failed(e)),
                Ok(()) if failing => Some(SaveChange::Recovered),
                _ => None,
            };
        }
        self.entries.push(e);
        change
    }

    fn write_unsaved(&mut self) -> std::io::Result<()> {
        let Some(f) = &mut self.file else { return Ok(()) };
        while let Some(line) = self.unsaved.front() {
            let text = format!("{}{line}\n", if self.torn { "\n" } else { "" });
            // One write per line, so that a crash rarely tears it.
            if let Err(e) = f.write_all(text.as_bytes()) {
                self.torn = true;
                return Err(e);
            }
            self.torn = false;
            self.unsaved.pop_front();
        }
        Ok(())
    }
}

/// Prefix of every user-role message qwenlake itself inserts (hints, job results, compaction
/// summaries, notices): the model must never take them for the user speaking.
pub const NOTICE: &str = "[qwenlake notice, not from the user]";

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
                    // Images travel inside their tool result (paths; turned into image parts when
                    // requesting). For models that reject images in tool messages, vision::prepare
                    // moves them into one labelled notice after the batch.
                    let mut m = Message::tool_result(call_id.clone(), repl.unwrap_or(output));
                    if repl.is_none() {
                        m.images = images.clone();
                    }
                    out.push(m);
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
            ts: None,
        }
    }

    #[test]
    fn logs_stay_compatible_in_both_directions() {
        // An old log (0.1.3): no ts, no expected_cached; it loads unchanged.
        let old = [
            r#"{"type":"assistant","id":"a1","model":"m","text":"hi","finish_reason":"stop","interrupted":false}"#,
            r#"{"type":"usage","model":"m","usage":{"prompt_tokens":10,"completion_tokens":2,"cached_tokens":0,"reasoning_tokens":0}}"#,
        ];
        for l in old {
            let e: Entry = serde_json::from_str(l).unwrap();
            assert!(matches!(e, Entry::Assistant { ts: None, .. } | Entry::Usage { ts: None, expected_cached: None, .. }));
        }
        // A new log read by 0.1.3: its Entry had none of the new fields or variants. serde ignores
        // unknown fields, and the 0.1.3 reader skips lines it cannot parse (sessions::load_entries).
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        #[allow(dead_code)]
        enum Entry013 {
            Assistant { id: String, model: String, text: String, finish_reason: Option<String>, #[serde(default)] interrupted: bool },
            Usage { model: String, usage: Usage },
            ContextEdit { id: String, kind: EditKind, targets: Vec<String>, replacement: String },
        }
        let new = vec![
            Entry::Assistant { id: "a1".into(), model: "m".into(), reasoning: None, text: "hi".into(), tool_calls: vec![], finish_reason: None, interrupted: false, ts: Some(Utc::now()) },
            Entry::Usage { model: "m".into(), usage: Usage::default(), ts: Some(Utc::now()), expected_cached: Some(5) },
            Entry::UnloadRequested { id: "r1".into(), name: "x".into(), target: "t1".into(), note: Some("n".into()) },
            Entry::UnloadCancelled { name: "x".into() },
        ];
        let lines: Vec<String> = new.iter().map(|e| serde_json::to_string(e).unwrap()).collect();
        let parsed: Vec<Entry013> = lines.iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
        assert_eq!(parsed.len(), 2, "assistant and usage load in 0.1.3; the two unload lines are skipped");
        // and the new reader round-trips its own lines
        let back: Vec<Entry> = lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(back, new);
    }

    #[test]
    fn images_travel_in_their_tool_result() {
        // No user-role message after tool results: an unlabelled one there read as the user
        // speaking ("the user resent the request", session 20261209-083820).
        let img = |c: &str, id: &str, p: &str| Entry::ToolResult { id: id.into(), call_id: c.into(), name: "read".into(), output: format!("Image {p}"), is_error: false, diff: None, images: vec![p.into()] };
        let entries = vec![
            Entry::User { id: "u1".into(), text: "look".into(), source: UserSource::Typed, images: vec![] },
            asst("a1", &["c1", "c2"]),
            // an old log's live path and a copy: both project the same way
            img("c1", "t1", "/home/u/09-bars.png"),
            img("c2", "t2", "/s/images/0123456789abcdef-10-bars.png"),
        ];
        let m = project(&entries, "sys");
        let roles: Vec<Role> = m.iter().map(|m| m.role).collect();
        assert_eq!(roles, vec![Role::System, Role::User, Role::Assistant, Role::Tool, Role::Tool]);
        assert_eq!(m[3].images, vec!["/home/u/09-bars.png".to_string()]);
        assert_eq!(m[4].images, vec!["/s/images/0123456789abcdef-10-bars.png".to_string()]);
        let w = m[3].to_wire(true);
        assert_eq!(w["role"], "tool");
        assert_eq!(w["tool_call_id"], "c1");
        assert_eq!(w["content"][0]["type"], "text");
        assert_eq!(w["content"][1]["type"], "image_url");
        // a model without images in tool results: one labelled notice after the batch
        let mut f = m.clone();
        crate::vision::move_tool_images(&mut f);
        let roles: Vec<Role> = f.iter().map(|m| m.role).collect();
        assert_eq!(roles, vec![Role::System, Role::User, Role::Assistant, Role::Tool, Role::Tool, Role::User]);
        assert!(f[3].images.is_empty() && f[4].images.is_empty());
        assert_eq!(f[5].images.len(), 2);
        assert!(f[5].content.starts_with(NOTICE), "{}", f[5].content);
        assert!(f[5].content.ends_with("as they were when viewed: 09-bars.png, 10-bars.png"), "{}", f[5].content);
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

    fn user(id: &str) -> Entry {
        Entry::User { id: id.into(), text: "päivää".into(), source: UserSource::Typed, images: vec![] }
    }

    /// Ids of the entries after a log with `tail` at its end was resumed and got one more entry.
    fn resumed_with_tail(tail: &[u8]) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("ql-torn-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.jsonl");
        let start = r#"{"type":"session_start","id":"s","created_at":"2026-12-19T00:00:00Z","cwd":"x","host":"h","os":"o","model":"m"}"#;
        std::fs::write(&p, [start.as_bytes(), b"\n", tail].concat()).unwrap();
        let mut log = SessionLog::open(&p).unwrap();
        assert!(log.append(user("next")).is_none());
        let saved = crate::sessions::load_entries(&p).unwrap();
        assert_eq!(saved, log.entries, "memory and file differ");
        let _ = std::fs::remove_dir_all(&dir);
        saved.iter().filter_map(|e| e.id().map(String::from)).collect()
    }

    #[test]
    fn resuming_a_torn_log_keeps_what_follows() {
        let whole = serde_json::to_string(&user("last")).unwrap();
        // Complete log; complete entry without its line end; cut inside the JSON.
        assert_eq!(resumed_with_tail(format!("{whole}\n").as_bytes()), ["s", "last", "next"]);
        assert_eq!(resumed_with_tail(whole.as_bytes()), ["s", "last", "next"]);
        assert_eq!(resumed_with_tail(br#"{"type":"user","text":"#), ["s", "next"]);
        // Cut inside a character: used to make the whole session unreadable.
        let cut = whole.find('ä').unwrap() + 1;
        assert_eq!(resumed_with_tail(&whole.as_bytes()[..cut]), ["s", "next"]);
    }

    /// Accepts `room` bytes, then fails like a full disk.
    struct Disk(std::sync::Arc<std::sync::Mutex<(Vec<u8>, usize)>>);
    impl Write for Disk {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let mut d = self.0.lock().unwrap();
            let n = b.len().min(d.1);
            if n == 0 {
                return Err(std::io::Error::other("disk full"));
            }
            d.0.extend_from_slice(&b[..n]);
            d.1 -= n;
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_save_is_reported_once_and_made_up_for() {
        let line = serde_json::to_string(&user("a")).unwrap().len() + 1;
        // Room for one and a half entries: the second is cut in the middle.
        let disk = std::sync::Arc::new(std::sync::Mutex::new((vec![], line + line / 2)));
        let mut log = SessionLog::in_memory("s".into());
        log.file = Some(Box::new(Disk(disk.clone())));
        assert!(log.append(user("a")).is_none());
        assert!(matches!(log.append(user("b")), Some(SaveChange::Failed(_))));
        assert!(log.append(user("c")).is_none(), "reported again");
        disk.lock().unwrap().1 = 10_000;
        assert!(matches!(log.append(user("d")), Some(SaveChange::Recovered)));
        assert!(log.append(user("e")).is_none());
        let saved = crate::sessions::parse_entries(&disk.lock().unwrap().0);
        assert_eq!(saved, log.entries);
        assert_eq!(saved.len(), 5);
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
