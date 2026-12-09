//! Context compaction: summarize older steps so the agent can continue without relearning.
//!
//! After compaction the model sees: system prompt → one user message holding
//! (a) a structured summary of everything before the split point (merging any earlier summary),
//! (b) every user message so far, verbatim (budgeted) → the recent steps, verbatim.
//! The split always lands on a step boundary, so tool calls and results are never separated.

use crate::log::{EditKind, Entry, UserSource};
use crate::tools::truncate_middle;
use std::collections::{HashMap, HashSet};

pub const SYSTEM: &str = "You compact the working memory of an autonomous coding and system-maintenance agent. \
Older parts of its conversation are about to be deleted. After this, the agent will see ONLY: your summary, \
the user's messages (verbatim, supplied separately), and its most recent steps. It must be able to continue \
the work immediately, without asking the user to repeat anything and without redoing research.

Write a dense, factual markdown summary with exactly these sections:

## Goal
The user's overall objective, success criteria, constraints and stated preferences.
## Current state
What is done and verified, and what is in progress right now (specific files, functions, commands, hosts).
## Next steps
Ordered list of the concrete actions the agent was about to take. The first item is the immediate next action.
## Key facts
Exact paths, commands that worked, versions, config values, IDs, URLs, hostnames, error messages and their fixes.
## Files
Files created, modified or relied on, each with its role and current state.
## Decisions
Decisions made and why, including what the user approved or rejected.
## Dead ends
Approaches that failed and must not be repeated, with the reason.
## Open questions
Unanswered questions and pending user requests.

Rules: preserve identifiers, paths, numbers and commands exactly; never invent; no pleasantries; prefer terse \
bullets; state each fact once, in the section where it fits best; write \"none\" for empty sections. If the transcript starts with an earlier summary, merge it: keep what is \
still relevant, drop what is obsolete. Stay under about 1500 words.";

/// Which entries are hidden or replaced, from all `ContextEdit`s in the log.
#[derive(Default)]
pub struct View<'a> {
    /// Entry id → summary text, emitted as a user message at that position (compaction anchor).
    pub anchors: HashMap<&'a str, &'a str>,
    /// Entry id → replacement content (unload/trim).
    pub replaced: HashMap<&'a str, &'a str>,
    pub dropped: HashSet<&'a str>,
}

impl<'a> View<'a> {
    pub fn of(entries: &'a [Entry]) -> Self {
        let mut v = View::default();
        for e in entries {
            if let Entry::ContextEdit { kind, targets, replacement, .. } = e {
                let Some((first, rest)) = targets.split_first() else { continue };
                match kind {
                    EditKind::Compact => {
                        v.dropped.remove(first.as_str());
                        v.anchors.insert(first.as_str(), replacement.as_str());
                    }
                    _ => {
                        v.replaced.insert(first.as_str(), replacement.as_str());
                    }
                }
                v.dropped.extend(rest.iter().map(String::as_str));
            }
        }
        v
    }
}

pub struct Plan {
    /// Entries `[0, split)` are compacted.
    pub split: usize,
    pub targets: Vec<String>,
}

pub fn entry_chars(e: &Entry) -> usize {
    match e {
        Entry::User { text, .. } => text.len(),
        Entry::Assistant { reasoning, text, tool_calls, .. } => {
            text.len() + reasoning.as_ref().map_or(0, |r| r.len()) + tool_calls.iter().map(|c| c.arguments.len() + c.name.len()).sum::<usize>()
        }
        Entry::ToolResult { output, .. } => output.len(),
        _ => 0,
    }
}

/// Choose the split: the earliest step boundary whose tail fits in `keep_recent_chars`
/// (or the last boundary if even the final step is larger). Returns None if nothing new would be compacted.
pub fn plan(entries: &[Entry], keep_recent_chars: usize) -> Option<Plan> {
    let view = View::of(entries);
    let boundaries: Vec<usize> = (1..entries.len())
        .filter(|&i| matches!(entries[i], Entry::User { .. } | Entry::Assistant { .. }))
        .collect();
    let mut suffix = vec![0usize; entries.len() + 1];
    for i in (0..entries.len()).rev() {
        suffix[i] = suffix[i + 1] + entry_chars(&entries[i]);
    }
    let split = boundaries.iter().copied().find(|&i| suffix[i] <= keep_recent_chars).or_else(|| boundaries.last().copied())?;
    // Something not yet summarized must lie before the split.
    let fresh = entries[..split].iter().any(|e| {
        matches!(e, Entry::User { .. } | Entry::Assistant { .. } | Entry::ToolResult { .. })
            && e.id().is_some_and(|id| !view.dropped.contains(id) && !view.anchors.contains_key(id))
    });
    if !fresh {
        return None;
    }
    let targets = entries[..split].iter().filter_map(|e| e.id().map(String::from)).collect();
    Some(Plan { split, targets })
}

/// Render entries `[0, split)` as a plain-text transcript for the summarizer, honoring earlier edits.
pub fn transcript(entries: &[Entry], split: usize) -> String {
    let view = View::of(entries);
    let mut out = String::new();
    for e in &entries[..split] {
        let id = e.id().unwrap_or("");
        if let Some(s) = view.anchors.get(id) {
            out.push_str("[earlier summary]\n");
            out.push_str(s);
            out.push_str("\n\n");
            continue;
        }
        if view.dropped.contains(id) {
            continue;
        }
        match e {
            Entry::User { text, source, .. } => {
                let who = match source {
                    UserSource::Shell => "user ran shell",
                    UserSource::Hint => "harness hint",
                    _ => "user",
                };
                out.push_str(&format!("[{who}]\n{}\n\n", truncate_middle(text, 8000)));
            }
            Entry::Assistant { reasoning, text, tool_calls, .. } => {
                if let Some(r) = reasoning.as_ref().filter(|r| !r.trim().is_empty()) {
                    let tail: String = r.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
                    out.push_str(&format!("[assistant thinking, tail]\n{}\n\n", tail.trim()));
                }
                if !text.trim().is_empty() {
                    out.push_str(&format!("[assistant]\n{}\n\n", truncate_middle(text, 6000)));
                }
                for c in tool_calls {
                    out.push_str(&format!("[assistant calls {}] {}\n", c.name, truncate_middle(&c.arguments, 3000)));
                }
            }
            Entry::ToolResult { name, output, is_error, .. } => {
                let st = if *is_error { "error" } else { "ok" };
                let replaced = view.replaced.get(id).copied().unwrap_or(output);
                out.push_str(&format!("[{name} result: {st}]\n{}\n\n", truncate_middle(replaced, 3000)));
            }
            Entry::Note { text } => out.push_str(&format!("[note] {text}\n")),
            _ => {}
        }
    }
    out
}

/// All user messages before `split`, verbatim, within a character budget.
pub fn user_messages(entries: &[Entry], split: usize, budget: usize) -> String {
    let msgs: Vec<(String, &UserSource)> = entries[..split]
        .iter()
        .filter_map(|e| match e {
            Entry::User { source: UserSource::Hint, .. } => None,
            Entry::User { text, source, .. } => Some((text.clone(), source)),
            _ => None,
        })
        .collect();
    if msgs.is_empty() {
        return String::new();
    }
    let per = (budget / msgs.len()).clamp(400, 4000);
    let mut parts: Vec<String> = msgs
        .iter()
        .enumerate()
        .map(|(i, (t, src))| {
            // The first message usually states the task: give it more room.
            let cap = if i == 0 { budget / 3 } else if **src == UserSource::Shell { 600 } else { per };
            let tag = if **src == UserSource::Shell { " (shell command the user ran)" } else { "" };
            format!("{}.{tag} {}", i + 1, truncate_middle(t.trim(), cap.max(400)))
        })
        .collect();
    // Still too long: drop middle messages (keep the first and the most recent ones).
    let mut omitted = false;
    while parts.iter().map(String::len).sum::<usize>() > budget && parts.len() > 3 {
        parts.remove(if omitted { 2 } else { 1 });
        if !omitted {
            parts.insert(1, "[… some earlier messages omitted …]".into());
            omitted = true;
        }
    }
    parts.join("\n\n")
}

pub fn replacement(summary: &str, users: &str, n: usize) -> String {
    let when = chrono::Local::now().format("%Y-%m-%d %H:%M");
    let mut s = format!(
        "{} Context compacted ({n}×, latest {when}). Earlier steps were replaced by the summary below. \
         Continue the work from \"Next steps\" on your own; do not ask the user to repeat anything. \
         Re-read files if you need their exact current contents.\n\n{}\n",
        crate::log::NOTICE,
        summary.trim()
    );
    if !users.is_empty() {
        s.push_str("\n## User messages so far (verbatim, oldest first)\n\n");
        s.push_str(users);
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::{new_id, project};
    use ql_provider::{Role, ToolCall};

    fn user(t: &str) -> Entry {
        Entry::User { id: new_id(), text: t.into(), source: UserSource::Typed, images: vec![] }
    }
    fn call(text: &str, args: &str) -> (Entry, Entry) {
        let cid = new_id();
        (
            Entry::Assistant {
                id: new_id(),
                model: "m".into(),
                reasoning: None,
                text: text.into(),
                tool_calls: vec![ToolCall { id: cid.clone(), name: "shell".into(), arguments: args.into() }],
                finish_reason: None,
                interrupted: false,
                ts: None,
            },
            Entry::ToolResult { id: new_id(), call_id: cid, name: "shell".into(), output: "x".repeat(1000), is_error: false, diff: None , images: vec![]},
        )
    }
    fn start() -> Entry {
        Entry::SessionStart {
            id: new_id(),
            created_at: chrono::Utc::now(),
            cwd: ".".into(),
            host: "h".into(),
            os: "linux".into(),
            model: "m".into(),
            metadata: Default::default(),
        }
    }

    fn session(steps: usize) -> Vec<Entry> {
        let mut v = vec![start(), user("Build the thing. Goal: X.")];
        for i in 0..steps {
            let (a, r) = call(&format!("step {i}"), r#"{"command":"ls"}"#);
            v.push(a);
            v.push(r);
        }
        v
    }

    #[test]
    fn split_on_step_boundary_keeps_tail() {
        let e = session(10);
        let p = plan(&e, 2500).unwrap();
        assert!(matches!(e[p.split], Entry::Assistant { .. }));
        // tail fits budget: 2 steps of ~1.05k chars
        let tail: usize = e[p.split..].iter().map(entry_chars).sum();
        assert!(tail <= 2500);
        assert_eq!(p.targets.len(), p.split);
    }

    #[test]
    fn projection_after_compaction_is_valid_and_repeatable() {
        let mut e = session(10);
        let p = plan(&e, 2500).unwrap();
        let first_split = p.split;
        e.push(Entry::ContextEdit { id: new_id(), kind: EditKind::Compact, targets: p.targets, replacement: "SUMMARY-1".into() });
        let m = project(&e, "sys");
        assert_eq!(m[0].role, Role::System);
        assert_eq!(m[1].role, Role::User);
        assert_eq!(m[1].content, "SUMMARY-1");
        assert_eq!(m[2].role, Role::Assistant);
        // every tool call has its result
        let calls: usize = m.iter().map(|x| x.tool_calls.len()).sum();
        let results = m.iter().filter(|x| x.role == Role::Tool).count();
        assert_eq!(calls, results);

        // nothing new → no second compaction
        assert!(plan(&e, 1_000_000).is_none());

        // more work, compact again: the earlier summary is merged via the transcript
        for i in 0..6 {
            let (a, r) = call(&format!("later {i}"), "{}");
            e.push(a);
            e.push(r);
        }
        let p2 = plan(&e, 2500).unwrap();
        assert!(p2.split > first_split);
        let t = transcript(&e, p2.split);
        assert!(t.starts_with("[earlier summary]\nSUMMARY-1"));
        e.push(Entry::ContextEdit { id: new_id(), kind: EditKind::Compact, targets: p2.targets, replacement: "SUMMARY-2".into() });
        let m = project(&e, "sys");
        assert_eq!(m[1].content, "SUMMARY-2");
        assert!(!m.iter().any(|x| x.content == "SUMMARY-1"));
        let calls: usize = m.iter().map(|x| x.tool_calls.len()).sum();
        assert_eq!(calls, m.iter().filter(|x| x.role == Role::Tool).count());
    }

    #[test]
    fn user_messages_verbatim_and_budgeted() {
        let mut e = vec![start(), user("FIRST: the real goal")];
        for i in 0..50 {
            e.push(user(&format!("msg {i} {}", "y".repeat(300))));
        }
        let u = user_messages(&e, e.len(), 4000);
        assert!(u.starts_with("1. FIRST: the real goal"));
        assert!(u.contains("omitted"));
        assert!(u.contains("msg 49"));
        assert!(u.len() <= 4600);
    }
}
