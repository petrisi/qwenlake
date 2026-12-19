//! What `qwenlake mcp` does with a server, shared by the per-call path (the CLI connects, works,
//! disconnects) and the session path (the running qwenlake holds the connection): the approval
//! gate, tool-definition pinning, and the operations themselves. The session runs the gate
//! itself for the servers it holds, so a process with the channel token can't skip it.

use crate::approval::Answer;
use crate::client::Connection;
use crate::{config, trust};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Ask the user: (summary, reason, session key) → the answer, or `None` when nobody can be asked.
pub type Ask = Arc<dyn Fn(String, String, String) -> BoxFut<Option<Result<Answer>>> + Send + Sync>;

/// Ask through the running qwenlake's approval channel (from the environment).
pub fn channel_ask() -> Ask {
    Arc::new(|summary, reason, key| Box::pin(async move { crate::approval::ask(&summary, &reason, &key).await }))
}

/// One operation on a server, as the CLI names it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "method", rename_all = "lowercase")]
pub enum Method {
    Tools,
    Schema {
        tool: String,
    },
    Call {
        tool: String,
        #[serde(default)]
        args: serde_json::Map<String, Value>,
        #[serde(default)]
        timeout: Option<u64>,
    },
    Resources {
        #[serde(default)]
        read: Option<String>,
    },
    Prompts {
        #[serde(default)]
        get: Option<String>,
        #[serde(default)]
        args: serde_json::Map<String, Value>,
    },
    /// Session only: stop the server (its state is dropped). Needs no approval.
    Stop,
    /// Session only: names of the servers the session is running (any `server` value).
    Status,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Op {
    pub server: String,
    #[serde(flatten)]
    pub method: Method,
}

impl Op {
    /// What the approval prompt shows. Built from the operation itself, so a requester can't
    /// describe one call and send another.
    pub fn summary(&self) -> String {
        let server = &self.server;
        match &self.method {
            Method::Tools => format!("qwenlake mcp tools {server}"),
            Method::Schema { tool } => format!("qwenlake mcp schema {server} {tool}"),
            Method::Call { tool, args, .. } => format!("qwenlake mcp call {server} {tool} {}", truncate(&Value::Object(args.clone()).to_string(), 300)),
            Method::Resources { read: Some(u) } => format!("qwenlake mcp resources {server} --read {u}"),
            Method::Resources { read: None } => format!("qwenlake mcp resources {server}"),
            Method::Prompts { .. } => format!("qwenlake mcp prompts {server}"),
            Method::Stop => format!("qwenlake mcp stop {server}"),
            Method::Status => "qwenlake mcp servers".into(),
        }
    }

    /// The per-call timeout for the operation (for the connection's other requests, the defaults).
    pub fn call_timeout(&self, s: &config::Server) -> Option<Duration> {
        match &self.method {
            Method::Call { timeout, .. } => timeout.or(s.timeout).map(Duration::from_secs),
            _ => s.timeout.map(Duration::from_secs),
        }
    }
}

pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

/// The result of an operation that got past the gate, or a refusal by the user (with what to
/// tell the agent). Nothing here prints: in a session this runs inside the TUI.
#[derive(Debug)]
pub enum Outcome {
    Done(Value),
    Denied(String),
}

/// The gate's refusal, as the agent sees it.
pub fn denied(summary: &str) -> String {
    format!("denied by the user: {summary}")
}

/// Ask the user; without anyone to ask, refuse with how to get there.
pub async fn approved(ask: &Ask, summary: &str, reason: &str, key: &str, session_ok: bool) -> Result<bool> {
    // The "a" hint belongs to the prompt only (not to the refusal below).
    let prompt_reason = if session_ok { format!("{reason}; a = allow it for this session") } else { reason.to_string() };
    match ask(summary.to_string(), prompt_reason, if session_ok { key.to_string() } else { String::new() }).await {
        Some(answer) => match answer? {
            Answer::Once | Answer::Session => Ok(true),
            Answer::Deny => Ok(false),
        },
        None => bail!(
            "{reason}.\nNo approval is possible here (no qwenlake session to ask). Run it inside qwenlake \
             — the agent's commands, or `!qwenlake mcp …` typed at the prompt — where the user is asked, \
             or trust the server there first: `!qwenlake mcp trust <server>`."
        ),
    }
}

/// Trusted servers pass; others need approval for this contact.
pub async fn gate(ask: &Ask, s: &config::Server, trust_path: &Path, summary: &str) -> Result<bool> {
    if trust::TrustFile::load(trust_path)?.is_trusted(&s.name, &s.identity) {
        return Ok(true);
    }
    let reason = format!("MCP server '{}' is not trusted ({})", s.name, s.describe());
    approved(ask, summary, &reason, &format!("mcp:{}", s.identity), true).await
}

/// Pin definitions on first approved use; a changed one needs approval (with a diff) even for a
/// trusted server. `only` limits the check to one tool (call/schema). `Some(message)`: refused.
pub async fn check_pins(ask: &Ask, s: &config::Server, trust_path: &Path, tools: &[Value], only: Option<&str>) -> Result<Option<String>> {
    let now: Vec<(String, String)> = tools
        .iter()
        .filter(|x| only.is_none_or(|o| x["name"] == o))
        .map(|t| (t["name"].as_str().unwrap_or("?").to_string(), trust::canonical(t)))
        .collect();
    loop {
        let t = trust::TrustFile::load(trust_path)?;
        // What the decision below is based on.
        let seen: Vec<Option<String>> = now.iter().map(|(n, _)| t.pinned(&s.identity, n).cloned()).collect();
        if now.iter().zip(&seen).all(|((_, def), old)| old.as_ref() == Some(def)) {
            return Ok(None);
        }
        let changed: Vec<(&String, &String, &String)> =
            now.iter().zip(&seen).filter_map(|((n, def), old)| old.as_ref().filter(|o| *o != def).map(|o| (n, o, def))).collect();
        if !changed.is_empty() {
            let names: Vec<&str> = changed.iter().map(|(n, _, _)| n.as_str()).collect();
            let mut diff = String::new();
            for (n, old, new) in &changed {
                diff.push_str(&format!("{n}:\n{}", trust::diff(old, new)));
            }
            let summary = format!("qwenlake mcp: tool definition changed on '{}': {}  [server id {}]", s.name, names.join(", "), &s.identity[..8]);
            let reason = format!("approve the changed definition{} (a changed description can carry instructions):\n{}", if names.len() > 1 { "s" } else { "" }, diff.trim_end());
            if !approved(ask, &summary, &reason, "", false).await? {
                return Ok(Some(format!("{}\nnot approved; the changed tool definitions:\n{diff}", denied(&summary))));
            }
        }
        // The prompt can stay open for long: pin only if these tools' pins are still the ones the
        // user was asked about. If not, start over with the new ones.
        let saved = trust::TrustFile::update(trust_path, |t| {
            let same = now.iter().zip(&seen).all(|((n, _), old)| t.pinned(&s.identity, n) == old.as_ref());
            if same {
                for (n, def) in &now {
                    t.pin(&s.identity, n, def.clone());
                }
            }
            same
        })?;
        if saved {
            return Ok(None);
        }
    }
}

pub fn find_tool<'a>(tools: &'a [Value], server: &str, tool: &str) -> Result<&'a Value> {
    tools.iter().find(|t| t["name"] == tool).ok_or_else(|| {
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        anyhow!("server '{server}' has no tool '{tool}' (tools: {})", names.join(", "))
    })
}

/// Run an operation on a connected server (the gate has already passed). Tool definitions are
/// checked against their pins before they are shown or called.
pub async fn execute(ask: &Ask, op: &Op, s: &config::Server, c: &Connection, trust_path: &Path) -> Result<Outcome> {
    let server = &op.server;
    Ok(match &op.method {
        Method::Tools => {
            let tools = c.tools().await?;
            if let Some(m) = check_pins(ask, s, trust_path, &tools, None).await? {
                return Ok(Outcome::Denied(m));
            }
            Outcome::Done(Value::Array(tools))
        }
        Method::Schema { tool } => {
            let tools = c.tools().await?;
            let t = find_tool(&tools, server, tool)?.clone();
            if let Some(m) = check_pins(ask, s, trust_path, &tools, Some(tool)).await? {
                return Ok(Outcome::Denied(m));
            }
            Outcome::Done(t)
        }
        Method::Call { tool, args, .. } => {
            let tools = c.tools().await?;
            find_tool(&tools, server, tool)?;
            if let Some(m) = check_pins(ask, s, trust_path, &tools, Some(tool)).await? {
                return Ok(Outcome::Denied(m));
            }
            Outcome::Done(c.call(tool, args.clone(), op.call_timeout(s)).await?)
        }
        Method::Resources { read: Some(u) } => Outcome::Done(c.read(u).await?),
        Method::Resources { read: None } => Outcome::Done(Value::from(c.resources().await?)),
        Method::Prompts { get: Some(name), args } => Outcome::Done(c.prompt(name, args.clone()).await?),
        Method::Prompts { get: None, .. } => Outcome::Done(Value::from(c.prompts().await?)),
        Method::Stop | Method::Status => bail!("'{}' is only for servers the qwenlake session holds", op.summary()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_round_trip_and_summaries_come_from_the_op() {
        let op = Op { server: "cad".into(), method: Method::Call { tool: "execute".into(), args: serde_json::from_str(r#"{"code": "box()"}"#).unwrap(), timeout: Some(60) } };
        let j = serde_json::to_string(&op).unwrap();
        assert!(j.contains(r#""method":"call""#), "{j}");
        assert_eq!(serde_json::from_str::<Op>(&j).unwrap(), op);
        assert_eq!(op.summary(), r#"qwenlake mcp call cad execute {"code":"box()"}"#);
        let stop: Op = serde_json::from_str(r#"{"server": "cad", "method": "stop"}"#).unwrap();
        assert_eq!(stop.method, Method::Stop);
        assert!(serde_json::from_str::<Op>(r#"{"server": "cad", "method": "rm"}"#).is_err());
    }

    fn server(name: &str, id: char) -> config::Server {
        let transport = config::Transport::Http { url: "http://localhost".into(), headers: Default::default() };
        config::Server { name: name.into(), transport, timeout: None, identity: id.to_string().repeat(64), session: false }
    }

    /// Approves every prompt, after running `meanwhile` with the number of the prompt.
    fn approve_after(meanwhile: impl Fn(usize) + Send + Sync + 'static) -> (Ask, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = n.clone();
        let ask: Ask = std::sync::Arc::new(move |_, _, _| {
            meanwhile(count.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
            Box::pin(async { Some(Ok(Answer::Once)) })
        });
        (ask, n)
    }

    #[tokio::test]
    async fn an_approval_keeps_what_others_changed_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust.json");
        let (a, b) = (server("a", 'a'), server("b", 'b'));
        let tool = |d: &str| serde_json::json!({"name": "t", "description": d});
        trust::TrustFile::update(&path, |t| {
            t.pin(&a.identity, "t", trust::canonical(&tool("old")));
            t.trusted.insert("c".into(), "c".into());
        })
        .unwrap();
        let (p, b_id) = (path.clone(), b.identity.clone());
        // While the prompt is open: another server gets its pin, and the user takes back trust.
        let (ask, prompts) = approve_after(move |_| {
            trust::TrustFile::update(&p, |t| {
                t.pin(&b_id, "t", "{}".into());
                t.trusted.remove("c");
            })
            .unwrap();
        });
        assert_eq!(check_pins(&ask, &a, &path, &[tool("new")], None).await.unwrap(), None);
        let t = trust::TrustFile::load(&path).unwrap();
        assert_eq!(t.pinned(&a.identity, "t"), Some(&trust::canonical(&tool("new"))));
        assert!(t.pinned(&b.identity, "t").is_some() && !t.is_trusted("c", "c"));
        assert_eq!(prompts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_approval_counts_only_for_the_change_it_showed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust.json");
        let a = server("a", 'a');
        trust::TrustFile::update(&path, |t| t.pin(&a.identity, "t", "first".into())).unwrap();
        let (p, id) = (path.clone(), a.identity.clone());
        let (ask, prompts) = approve_after(move |n| {
            if n == 0 {
                trust::TrustFile::update(&p, |t| t.pin(&id, "t", "second".into())).unwrap();
            }
        });
        let new = serde_json::json!({"name": "t", "description": "new"});
        assert_eq!(check_pins(&ask, &a, &path, std::slice::from_ref(&new), None).await.unwrap(), None);
        assert_eq!(prompts.load(std::sync::atomic::Ordering::SeqCst), 2, "asked again, against the newer pin");
        assert_eq!(trust::TrustFile::load(&path).unwrap().pinned(&a.identity, "t"), Some(&trust::canonical(&new)));
    }
}
