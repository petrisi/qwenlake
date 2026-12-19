//! The `agent` tool: delegate a self-contained task to a child agent with a fresh context.
//! Children share the provider (and its global request cap), the skill library and the embedder;
//! the parent receives only the child's final report.

use crate::{AgentState, Command, CoreHandle, Event};
use ql_provider::ToolDef;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct SubagentConfig {
    /// Model for children (registry role `subagent`).
    pub model: String,
    /// Children running at once.
    pub max_parallel: usize,
    /// Model requests per child before it is told to report.
    pub max_steps: usize,
}

pub const ROLE_PROMPT: &str = "\n\nYou are a SUBAGENT: a parent agent delegated the task below to you. You cannot talk to \
the user or the parent until you finish, so work autonomously and efficiently with your tools. When done, reply with \
a concise final report for the parent: the answer or findings (with exact paths, commands, values), what you changed, \
and anything unresolved. The report is all the parent will see.";

pub fn definition(cfg: &SubagentConfig) -> ToolDef {
    ToolDef {
        name: "agent".into(),
        description: format!(
            "Delegate a self-contained task to a subagent that works in a fresh context with the same tools (except agent) \
             and returns only a final report. Use it for research or exploration that would flood your context (large \
             codebases, logs, documentation), for work needing large skills (pass them in `skills`), and for independent \
             subtasks: several agent calls in one step run in parallel (up to {}). The subagent cannot see this conversation: \
             put every needed detail (paths, goals, constraints, expected output) in `task`. If you have asked the user something \
             that could change the task, end your turn and wait for the answer before delegating it.",
            cfg.max_parallel
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "description": {"type": "string", "description": "3-6 word label shown to the user"},
                "task": {"type": "string", "description": "Complete, self-contained instructions and the expected report"},
                "skills": {"type": "array", "items": {"type": "string"}, "description": "Skill names to preload into the subagent"}
            },
            "required": ["description", "task"]
        }),
    }
}

pub struct ChildResult {
    pub report: String,
    pub session: String,
    pub tool_calls: usize,
    pub is_error: bool,
}

fn summarize(args: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
    let s = v["command"].as_str().or(v["path"].as_str()).or(v["query"].as_str()).or(v["name"].as_str()).unwrap_or("");
    let s = s.replace('\n', " ");
    if s.chars().count() > 100 { format!("{}…", s.chars().take(100).collect::<String>()) } else { s }
}

/// Run one child to completion, streaming its activity as `ToolOutput` lines for `call_id`.
pub async fn drive(mut h: CoreHandle, task: String, call_id: String, ev: mpsc::UnboundedSender<Event>, cancel: CancellationToken) -> ChildResult {
    let line = |s: String| {
        let _ = ev.send(Event::ToolOutput { call_id: call_id.clone(), chunk: s + "\n" });
    };
    let _ = h.commands.send(Command::Submit(task));
    let (mut session, mut current, mut last, mut calls, mut is_error, mut started, mut cancelled) =
        (String::new(), String::new(), String::new(), 0usize, false, false, false);
    loop {
        let e = tokio::select! {
            e = h.events.recv() => e,
            _ = cancel.cancelled(), if !cancelled => {
                cancelled = true;
                let _ = h.commands.send(Command::Cancel);
                let _ = h.commands.send(Command::Shutdown);
                continue;
            }
        };
        let Some(e) = e else { break };
        match e {
            Event::SessionStarted { id, .. } => session = id,
            Event::State(AgentState::Waiting) => started = true,
            Event::State(AgentState::Idle) if started => {
                let _ = h.commands.send(Command::Shutdown);
            }
            Event::ToolStarted { name, arguments, .. } => {
                calls += 1;
                line(format!("→ {name} {}", summarize(&arguments)));
            }
            Event::ToolFinished { is_error: true, output, .. } => line(format!("  ✗ {}", output.lines().next().unwrap_or("").chars().take(120).collect::<String>())),
            Event::TextDelta(d) => current.push_str(&d),
            Event::AssistantDone { .. } => {
                if !current.trim().is_empty() {
                    let first = current.trim().lines().next().unwrap_or("").chars().take(120).collect::<String>();
                    line(format!("· {first}"));
                    last = std::mem::take(&mut current);
                }
                current.clear();
            }
            Event::Error(err) => {
                is_error = true;
                line(format!("error: {err}"));
                if last.is_empty() {
                    last = format!("Subagent failed: {err}");
                }
            }
            Event::Exited => break,
            _ => {}
        }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), &mut h.task).await;
    if cancelled {
        return ChildResult { report: format!("[cancelled by user]\n{}", last.trim()), session, tool_calls: calls, is_error: true };
    }
    if last.trim().is_empty() {
        is_error = true;
        last = "Subagent finished without a report.".into();
    }
    ChildResult { report: last.trim().to_string(), session, tool_calls: calls, is_error }
}
