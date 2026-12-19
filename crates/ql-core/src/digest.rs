//! Session digests: a structured, searchable summary of each session, written to the knowledge folder.

use ql_memory::{SessionInfo, files, redact::redact};
use ql_provider::{ChatRequest, Message, Provider, StreamEvent, Usage, models};
use std::path::{Path, PathBuf};

pub const SYSTEM: &str = "You write the archival digest of one session of a coding and system-maintenance agent. \
Future sessions search these digests to avoid redoing work, so capture what would save time later.

Output exactly this format:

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

pub struct DigestResult {
    pub path: PathBuf,
    pub title: String,
    pub model: String,
    pub usage: Option<Usage>,
}

/// A failed digest. The request may still have used tokens.
#[derive(Debug)]
pub struct DigestError {
    pub message: String,
    pub model: String,
    pub usage: Option<Usage>,
}

impl std::fmt::Display for DigestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// " (12.3k tokens in, 0.6k out)" for messages about a digest; empty if the usage is unknown.
pub fn tokens_label(usage: Option<&Usage>) -> String {
    let k = |n: u64| if n < 1000 { n.to_string() } else { format!("{:.1}k", n as f64 / 1000.0) };
    usage.map(|u| format!(" ({} tokens in, {} out)", k(u.prompt_tokens), k(u.completion_tokens))).unwrap_or_default()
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

/// Summarize a session with the `digest` role model and write `<knowledge>/digests/…`.
pub async fn write(provider: &dyn Provider, info: &SessionInfo, knowledge: &Path) -> Result<DigestResult, DigestError> {
    let hour = chrono::Utc::now().format("%H").to_string().parse().unwrap_or(0);
    let reg = models::registry();
    let model = reg.role("digest", hour).unwrap_or("qwen3.8-flash").to_string();
    let transcript = ql_memory::render_transcript(info, 160_000);
    let req = ChatRequest {
        model: model.clone(),
        messages: vec![
            Message::system(SYSTEM),
            Message::user(format!(
                "Session {} in project {} (cwd {}), started {}.\n<transcript>\n{transcript}\n</transcript>\n\nWrite the digest now.",
                info.id, info.project, info.cwd, info.started
            )),
        ],
        tools: vec![],
        extra: reg.thinking_extra(&model, None),
        replay_reasoning: false,
    };
    let mut rx = provider.stream_chat(req);
    let (mut text, mut usage) = (String::new(), None);
    while let Some(ev) = rx.recv().await {
        match ev {
            Ok(StreamEvent::TextDelta(d)) => text.push_str(&d),
            Ok(StreamEvent::Usage(u)) => usage = Some(u),
            Ok(_) => {}
            Err(e) => return Err(DigestError { message: e.to_string(), model, usage }),
        }
    }
    // Never quote the output: in a notice it reads like a message to the user.
    let Some((title, tags, body)) = parse(&text) else {
        return Err(DigestError { message: format!("{model} did not answer in the digest format"), model, usage });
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
        model: model.clone(),
        covered: info.turns,
        agent_name: info.agent_name.clone(),
    };
    match files::write_digest(knowledge, &meta, &redact(&body)) {
        Ok(path) => Ok(DigestResult { path, title: meta.title, model, usage }),
        Err(e) => Err(DigestError { message: e.to_string(), model, usage }),
    }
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
