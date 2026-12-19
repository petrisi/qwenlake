//! Session digests: a structured, searchable summary of each session, written to the knowledge folder.
//!
//! A digest is asked for in the session's own context (its log as `project` shows it to a model)
//! with one final message. Compaction bounds that context whatever the session's length, so
//! nothing is cut here. What a compaction summary left out is not in the digest either.

use ql_memory::{SessionInfo, files, redact::redact};
use ql_provider::{ChatRequest, Message, Provider, StreamEvent, Usage, models};
use std::path::{Path, PathBuf};

use crate::log::{Entry, project};

const FORMAT: &str = "Output exactly this format:

TITLE: <specific one-line title, max 80 chars, e.g. \"Fix NFS stale handles on nas01 after export change\">
TAGS: <5-10 lowercase comma-separated keywords: technologies, hosts, components, problem types>

## Goal
What the user wanted.
## Outcome
What was achieved and the final state; say clearly if unfinished and what remains.
## Learned
Durable facts worth knowing next time (system layout, root causes, gotchas, versions): one bullet per \
self-contained fact, starting with its subjects in brackets, e.g. \
`- [nas01, nfs] Exports on nas01 live in /etc/exports.d, not /etc/exports.` Session-specific details, and facts about the agent's own tools or \
anything obvious from the environment, do not belong here; write \"none\" if nothing qualifies.
## Commands that worked
Exact commands, file edits or procedures that solved things (fenced blocks).
## Dead ends
What was tried and failed, and why.
## Files and hosts
Files, directories, services, hosts and URLs that were involved.

Rules: be specific and factual; keep exact identifiers, paths, commands and error messages; never invent; \
omit pleasantries; write \"none\" for empty sections; under about 600 words. Never include secrets.";

/// Tokens one digest request used.
pub type Spent = (String, Usage);

pub struct DigestResult {
    pub path: PathBuf,
    pub title: String,
    /// One per request that reported its usage (a failed first try included).
    pub spent: Vec<Spent>,
}

/// A failed digest. The requests may still have used tokens.
#[derive(Debug)]
pub struct DigestError {
    pub message: String,
    pub spent: Vec<Spent>,
}

impl std::fmt::Display for DigestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// " (112.3k tokens in, 98% cached, 0.6k out)" for messages about a digest; empty if unknown.
pub fn tokens_label(spent: &[Spent]) -> String {
    if spent.is_empty() {
        return String::new();
    }
    let mut u = Usage::default();
    spent.iter().for_each(|(_, s)| u.add(s));
    let k = |n: u64| if n < 1000 { n.to_string() } else { format!("{:.1}k", n as f64 / 1000.0) };
    format!(" ({} tokens in, {}% cached, {} out)", k(u.prompt_tokens), u.cached_tokens * 100 / u.prompt_tokens.max(1), k(u.completion_tokens))
}

/// The final message of a context, asking for the digest.
pub fn prompt() -> String {
    format!(
        "{} This session is over. Do not continue the work and do not call tools: your whole reply is the archival digest of \
         this session, from its first message to its last. If it contains a summary of compacted steps, that summary stands \
         for a whole earlier phase, often the larger one: the goal, outcome, facts, commands, dead ends and files of that \
         phase belong in the digest just as much as those of the recent steps. Future sessions search these digests to avoid redoing work, so capture what would save time later.\n\n{FORMAT}",
        crate::log::NOTICE
    )
}

/// Digest request for a stored session's log (`qwenlake history digest`) on the `digest` role
/// model, without tools.
pub fn log_request(entries: &[Entry], info: &SessionInfo) -> ChatRequest {
    let hour = chrono::Utc::now().format("%H").to_string().parse().unwrap_or(0);
    let reg = models::registry();
    let mut messages = project(entries, "You write the archival digest of a past session of a coding and system-maintenance agent. The session follows.");
    messages.push(Message::user(prompt()));
    let mut model = reg.role("digest", hour).unwrap_or("qwen3.8-flash");
    // Too long for the digest model (about 3 bytes per token): the session's own model read it before.
    if models::lookup(model).is_some_and(|m| m.context > 0 && crate::message_chars(&messages) as u64 / 3 > m.context * 9 / 10) {
        model = &info.model;
    }
    let caps = models::lookup(model);
    crate::vision::prepare(&mut messages, caps.is_some_and(|m| m.vision), caps.is_none_or(|m| m.tool_images));
    ChatRequest {
        model: model.to_string(),
        messages,
        tools: vec![],
        extra: reg.thinking_extra(model, None),
        replay_reasoning: caps.is_none_or(|m| m.replay_reasoning),
    }
}

/// Parse model output into (title, tags, body). Body must contain the required sections.
pub fn parse(out: &str) -> Option<(String, Vec<String>, String)> {
    let mut title = None;
    let mut tags = vec![];
    for line in out.lines().take(10) {
        let l = line.trim().trim_start_matches(['*', '#', ' ']);
        if let Some(t) = l.strip_prefix("TITLE:") {
            title = Some(t.trim().trim_matches(['"', '*']).trim().to_string());
        } else if let Some(t) = l.strip_prefix("TAGS:") {
            tags = t.trim().trim_start_matches('*').split(',').map(|s| s.trim().trim_matches('*').to_lowercase()).filter(|s| !s.is_empty()).take(12).collect();
        }
    }
    let body_start = out.find("## Goal")?;
    let body = out[body_start..].trim().to_string();
    if !body.contains("## Outcome") {
        return None;
    }
    let title = title.filter(|t| !t.is_empty())?;
    Some((title.chars().take(100).collect(), tags, body))
}

/// Digest a stored session from its log.
pub async fn write(provider: &dyn Provider, info: &SessionInfo, knowledge: &Path) -> Result<DigestResult, DigestError> {
    let entries = crate::sessions::load_entries(&info.path).map_err(|e| DigestError { message: e.to_string(), spent: vec![] })?;
    let req = log_request(&entries, info);
    write_with(provider, vec![req.clone(), req], info, knowledge).await
}

/// Try `requests` in order until one gives a digest, and write it to `<knowledge>/digests/…`.
/// A request that failed outright (not just an unusable reply) is not repeated on the same model.
pub async fn write_with(provider: &dyn Provider, requests: Vec<ChatRequest>, info: &SessionInfo, knowledge: &Path) -> Result<DigestResult, DigestError> {
    let (mut spent, mut message, mut broken) = (vec![], String::from("no request"), None);
    for req in requests {
        let model = req.model.clone();
        if broken.as_ref() == Some(&model) {
            continue;
        }
        let mut rx = provider.stream_chat(req);
        let (mut text, mut error, mut finished) = (String::new(), None, false);
        while let Some(ev) = rx.recv().await {
            match ev {
                Ok(StreamEvent::TextDelta(d)) => text.push_str(&d),
                Ok(StreamEvent::Usage(u)) => spent.push((model.clone(), u)),
                Ok(StreamEvent::Finish(_)) => finished = true,
                Ok(_) => {} // tool calls are ignored: the reply then has no digest
                Err(e) => {
                    error = Some(e.to_string());
                    break;
                }
            }
        }
        if !finished && error.is_none() {
            error = Some(ql_provider::ProviderError::incomplete().to_string());
        }
        if let Some(e) = error {
            message = e;
            broken = Some(model);
            continue;
        }
        let Some((title, tags, body)) = parse(&text) else {
            // Never quote the reply: in a notice it reads like a message to the user.
            message = format!("{model} did not answer in the digest format");
            continue;
        };
        let meta = files::DigestMeta {
            session: info.id.clone(),
            title: redact(&title),
            tags,
            project: info.project.clone(),
            cwd: info.cwd.clone(),
            host: info.host.clone(),
            started: info.started.clone(),
            written: chrono::Utc::now().to_rfc3339(),
            model,
            covered: info.turns,
            agent_name: info.agent_name.clone(),
        };
        return match files::write_digest(knowledge, &meta, &redact(&body)) {
            Ok(path) => Ok(DigestResult { path, title: meta.title, spent }),
            Err(e) => Err(DigestError { message: e.to_string(), spent }),
        };
    }
    Err(DigestError { message, spent })
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_digest_output() {
        let out = "**TITLE:** Fix NFS stale handles\nTAGS: nfs, NAS01 , mount\n\n## Goal\nfix\n## Outcome\nfixed\n## Learned\nx";
        let (t, tags, body) = super::parse(out).unwrap();
        assert_eq!(t, "Fix NFS stale handles");
        assert_eq!(tags, vec!["nfs", "nas01", "mount"]);
        assert!(body.starts_with("## Goal"));
        assert!(super::parse("## Goal\nx").is_none());
    }
}
