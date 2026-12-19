//! Mock provider for offline UI/core testing. Streams scripted reasoning + text and, when the
//! last user message mentions "run" or "shell", issues a `shell` tool call first.

use crate::{ChatRequest, Provider, ProviderError, Role, StreamEvent, Usage};
use std::time::Duration;
use tokio::sync::mpsc;

pub struct MockProvider {
    pub delay: Duration,
}

impl Default for MockProvider {
    fn default() -> Self {
        Self { delay: Duration::from_millis(30) }
    }
}

impl Provider for MockProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn stream_chat(&self, req: ChatRequest) -> mpsc::Receiver<Result<StreamEvent, ProviderError>> {
        let (tx, rx) = mpsc::channel(64);
        let delay = self.delay;
        tokio::spawn(async move {
            let last = req.messages.last().cloned();
            // qwenlake's own hints (skills, history) arrive as user messages; the mock reacts to what
            // the user typed.
            let last_user = req
                .messages
                .iter()
                .rev()
                .find(|m| m.role == Role::User && !m.content.starts_with("[qwenlake notice"))
                .map(|m| m.content.clone())
                .unwrap_or_default();
            let users: Vec<String> = req
                .messages
                .iter()
                .rev()
                .take_while(|m| m.role == Role::User)
                .map(|m| m.content.clone())
                .collect();
            if req.messages.first().is_some_and(|m| m.role == Role::System && m.content.contains("compact the working memory")) {
                let summary = "## Goal\nMock goal from the transcript.\n## Current state\nSome steps done.\n## Next steps\n1. Continue.\n\
                               ## Key facts\nnone\n## Files\nnone\n## Decisions\nnone\n## Dead ends\nnone\n## Open questions\nnone\n\
                               (padding so the summary passes the minimum length check of the harness)";
                for w in summary.split_inclusive(' ') {
                    if tx.send(Ok(StreamEvent::TextDelta(w.into()))).await.is_err() {
                        return;
                    }
                }
                let _ = tx.send(Ok(StreamEvent::Finish("stop".into()))).await;
                let _ = tx.send(Ok(StreamEvent::Usage(Usage { prompt_tokens: 5000, completion_tokens: 300, cached_tokens: 0, reasoning_tokens: 0 }))).await;
                return;
            }
            // "delegate …": fan out two parallel agent calls (tests the agent tool offline).
            if matches!(&last, Some(m) if m.role == Role::User) && last_user.contains("delegate") {
                for (i, who) in ["alpha", "beta"].iter().enumerate() {
                    let args = serde_json::json!({ "description": format!("say {who}"), "task": format!("Reply with the word {who}.") }).to_string();
                    let _ = tx
                        .send(Ok(StreamEvent::ToolCallDelta { index: i, id: Some(format!("agent_call_{i}")), name: Some("agent".into()), arguments: args }))
                        .await;
                }
                let _ = tx.send(Ok(StreamEvent::Finish("tool_calls".into()))).await;
                return;
            }
            // Subagent task from the test above: answer with the requested word.
            if let Some(w) = last_user.strip_prefix("Reply with the word ").map(|w| w.trim_end_matches('.').to_string()) {
                tokio::time::sleep(delay * 10).await;
                let _ = tx.send(Ok(StreamEvent::TextDelta(format!("Report: {w}")))).await;
                let _ = tx.send(Ok(StreamEvent::Finish("stop".into()))).await;
                return;
            }
            // Safeguard tests: commands the checker flags but that are harmless even if run
            // (a non-existent folder; a program that does not exist).
            let guarded = if last_user.contains("guard-confirm") {
                let pid = std::process::id();
                // PowerShell has no `rm -rf`, and an ignored error still makes `$?` false: end with
                // `exit 0` so a missing folder succeeds, as `rm -rf` does.
                Some(if cfg!(windows) {
                    format!(r"Remove-Item -Recurse -Force -ErrorAction Ignore D:\qwenlake-guard-test-nonexistent-{pid}; exit 0")
                } else {
                    format!("rm -rf /tmp/qwenlake-guard-test-nonexistent-{pid}")
                })
            } else if last_user.contains("show-session") {
                // Session-env tests: print the session id the shell tool sees.
                Some(if cfg!(windows) { "'SESSION=' + $env:QWENLAKE_SESSION_ID".to_string() } else { "echo \"SESSION=$QWENLAKE_SESSION_ID\"".to_string() })
            } else if last_user.contains("show-approval") {
                // MCP approval tests: print the approval channel the shell tool sees.
                Some(if cfg!(windows) { "'APPROVAL=' + $env:QWENLAKE_APPROVAL + ' ' + $env:QWENLAKE_APPROVAL_TOKEN".to_string() } else { "echo \"APPROVAL=$QWENLAKE_APPROVAL $QWENLAKE_APPROVAL_TOKEN\"".to_string() })
            } else if last_user.contains("show-qwenlake") {
                // Session PATH tests: which qwenlake a command reaches, and its version.
                Some(if cfg!(windows) { "'QL=' + (Get-Command qwenlake).Source; qwenlake --version".to_string() } else { "echo \"QL=$(command -v qwenlake)\"; qwenlake --version".to_string() })
            } else if last_user.contains("guard-block") {
                Some("mkfs.qwenlake-test /nonexistent-qwenlake-device".to_string())
            } else {
                None
            };
            // Parallel-call tests: "gen-batch PROGRAM" sends four `PROGRAM gen image "pN"` calls.
            if let (Some(prog), true) = (last_user.strip_prefix("gen-batch "), matches!(&last, Some(m) if m.role == Role::User)) {
                for i in 0..4 {
                    let args = serde_json::json!({ "command": format!("{} gen image \"p{}\"", prog.trim(), i + 1) }).to_string();
                    let id = format!("gen_{i}_{}", req.messages.len());
                    let _ = tx.send(Ok(StreamEvent::ToolCallDelta { index: i, id: Some(id), name: Some("shell".into()), arguments: args })).await;
                }
                let _ = tx.send(Ok(StreamEvent::Finish("tool_calls".into()))).await;
                return;
            }
            // Skill tests: "skill-load NAME" / "skill-unload NAME" call the skill tool.
            for action in ["load", "unload"] {
                if let (Some(name), true) = (last_user.strip_prefix(&format!("skill-{action} ")), matches!(&last, Some(m) if m.role == Role::User)) {
                    let args = serde_json::json!({ "action": action, "name": name.trim() }).to_string();
                    let id = format!("skill_{action}_{}", req.messages.len());
                    let _ = tx.send(Ok(StreamEvent::ToolCallDelta { index: 0, id: Some(id), name: Some("skill".into()), arguments: args })).await;
                    let _ = tx.send(Ok(StreamEvent::Finish("tool_calls".into()))).await;
                    return;
                }
            }
            // Image tests: view an image file with `read`.
            if let (Some(path), true) = (last_user.strip_prefix("view-image "), matches!(&last, Some(m) if m.role == Role::User)) {
                let args = serde_json::json!({ "path": path.trim() }).to_string();
                let _ = tx.send(Ok(StreamEvent::ToolCallDelta { index: 0, id: Some(format!("view_{}", req.messages.len())), name: Some("read".into()), arguments: args })).await;
                let _ = tx.send(Ok(StreamEvent::Finish("tool_calls".into()))).await;
                return;
            }
            // Cancel test: a read that never finishes (a FIFO with no writer).
            if let (Some(path), true) = (last_user.strip_prefix("hang-read "), matches!(&last, Some(m) if m.role == Role::User)) {
                let args = serde_json::json!({ "path": path.trim() }).to_string();
                let _ = tx.send(Ok(StreamEvent::ToolCallDelta { index: 0, id: Some("hang_call".into()), name: Some("read".into()), arguments: args })).await;
                let _ = tx.send(Ok(StreamEvent::Finish("tool_calls".into()))).await;
                return;
            }
            if let (Some(cmd), true) = (guarded, matches!(&last, Some(m) if m.role == Role::User)) {
                let args = serde_json::json!({ "command": cmd }).to_string();
                let _ = tx.send(Ok(StreamEvent::ToolCallDelta { index: 0, id: Some("guard_call".into()), name: Some("shell".into()), arguments: args })).await;
                let _ = tx.send(Ok(StreamEvent::Finish("tool_calls".into()))).await;
                return;
            }
            let wants_tool = matches!(&last, Some(m) if m.role == Role::User)
                && (last_user.contains("run") || last_user.contains("shell"));

            let reasoning = format!("The user said: \"{}\". Let me think about this step by step.", truncate(&last_user, 60));
            for w in reasoning.split_inclusive(' ') {
                if tx.send(Ok(StreamEvent::ReasoningDelta(w.into()))).await.is_err() {
                    return;
                }
                tokio::time::sleep(delay).await;
            }
            if wants_tool {
                let cmd = if cfg!(windows) { "Get-Date; Start-Sleep 2; 'done'" } else { "date; sleep 2; echo done" };
                let args = serde_json::json!({ "command": cmd }).to_string();
                let _ = tx
                    .send(Ok(StreamEvent::ToolCallDelta { index: 0, id: Some("mock_call_1".into()), name: Some("shell".into()), arguments: args }))
                    .await;
                let _ = tx.send(Ok(StreamEvent::Finish("tool_calls".into()))).await;
            } else {
                let mut text = String::from("**Mock reply.** ");
                if users.len() > 1 {
                    text.push_str(&format!("I received {} messages at once (queued ones included). ", users.len()));
                }
                if matches!(&last, Some(m) if m.role == Role::Tool) {
                    text.push_str(&format!("The tool returned:\n\n```\n{}\n```\n", truncate(&last.unwrap().content, 400)));
                }
                text.push_str("This is streamed text so you can test scrolling, queueing (type while I talk) and cancel (Esc). ");
                text.push_str("Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore.");
                for w in text.split_inclusive(' ') {
                    if tx.send(Ok(StreamEvent::TextDelta(w.into()))).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(delay).await;
                }
                let _ = tx.send(Ok(StreamEvent::Finish("stop".into()))).await;
            }
            let _ = tx
                .send(Ok(StreamEvent::Usage(Usage { prompt_tokens: 1200, completion_tokens: 80, cached_tokens: 800, reasoning_tokens: 20 })))
                .await;
        });
        rx
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { s.chars().take(n).collect::<String>() + "…" }
}
