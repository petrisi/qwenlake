//! Approval channel between `qwenlake mcp` (a child of the shell tool) and the running qwenlake,
//! whose UI shows the prompt. The parent listens on 127.0.0.1 (random port) and gives children
//! `QWENLAKE_APPROVAL` (address) and `QWENLAKE_APPROVAL_TOKEN`. One JSON request per connection,
//! size-limited; the token is compared in constant time.
//!
//! A request either asks the user (the default) or, with `op`, asks the session to run an MCP
//! operation on a server it holds (`"lifetime": "session"`). The session runs the approval gate
//! for those itself: the token is in every shell child's environment, so a request must never be
//! able to skip it.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::ops::{BoxFut, Op};

pub const ENV_ADDR: &str = "QWENLAKE_APPROVAL";
pub const ENV_TOKEN: &str = "QWENLAKE_APPROVAL_TOKEN";
const MAX_REQUEST: u64 = 1024 * 1024;
/// The largest operation result the session sends back (the CLI saves big output to a file).
pub const MAX_REPLY: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub token: String,
    /// What the prompt shows, e.g. "MCP blender › get_scene_info {}".
    #[serde(default)]
    pub summary: String,
    /// Why it is asked (untrusted server, changed tool definition…), may contain a diff.
    #[serde(default)]
    pub reason: String,
    /// Session-approval key ("a" answers apply to the same key for the rest of the session).
    #[serde(default)]
    pub key: String,
    /// Run this operation on a session-held server instead of asking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<Op>,
}

/// The session's answer to an operation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The user said no (the CLI exits with its "denied" code).
    #[serde(default)]
    pub denied: bool,
    /// Things the agent should know (a server started, restarted…), printed to stderr.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl OpReply {
    pub fn error(e: impl std::fmt::Display) -> Self {
        Self { error: Some(e.to_string()), ..Default::default() }
    }
}

/// Runs operations for the session-held servers.
pub type OpHandler = std::sync::Arc<dyn Fn(Op) -> BoxFut<OpReply> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Once,
    Session,
    Deny,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<Answer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mcp: Option<OpReply>,
}

/// Client side: ask the running qwenlake. `None` when there is no approval channel.
pub async fn ask(summary: &str, reason: &str, key: &str) -> Option<Result<Answer>> {
    let addr = std::env::var(ENV_ADDR).ok()?;
    let token = std::env::var(ENV_TOKEN).ok()?;
    Some(ask_at(&addr, &token, summary, reason, key).await)
}

pub async fn ask_at(addr: &str, token: &str, summary: &str, reason: &str, key: &str) -> Result<Answer> {
    let mut s = tokio::net::TcpStream::connect(addr).await.with_context(|| format!("approval channel {addr} not reachable"))?;
    let req = Request { token: token.into(), summary: summary.into(), reason: reason.into(), key: key.into(), op: None };
    let mut line = serde_json::to_string(&req)?;
    line.push('\n');
    s.write_all(line.as_bytes()).await?;
    let mut reply = String::new();
    BufReader::new(s).take(4096).read_line(&mut reply).await?;
    if reply.trim().is_empty() {
        bail!("the approval channel closed without an answer");
    }
    serde_json::from_str::<Reply>(reply.trim())?.answer.context("the approval channel sent no answer")
}

/// Client side: have the running qwenlake run an operation on a server it holds. `None` when
/// there is no channel (not inside a qwenlake session).
pub async fn op(op: &Op) -> Option<Result<OpReply>> {
    let addr = std::env::var(ENV_ADDR).ok()?;
    let token = std::env::var(ENV_TOKEN).ok()?;
    Some(op_at(&addr, &token, op).await)
}

pub async fn op_at(addr: &str, token: &str, op: &Op) -> Result<OpReply> {
    let mut s = tokio::net::TcpStream::connect(addr).await.with_context(|| format!("qwenlake session channel {addr} not reachable"))?;
    let req = Request { token: token.into(), summary: String::new(), reason: String::new(), key: String::new(), op: Some(op.clone()) };
    let mut line = serde_json::to_string(&req)?;
    if line.len() as u64 >= MAX_REQUEST {
        bail!("the request is too large ({} bytes; at most {} KiB)", line.len(), MAX_REQUEST / 1024);
    }
    line.push('\n');
    s.write_all(line.as_bytes()).await?;
    let mut reply = String::new();
    BufReader::new(s).take(MAX_REPLY as u64 + 64 * 1024).read_line(&mut reply).await?;
    if reply.trim().is_empty() {
        bail!("the qwenlake session closed the channel without an answer");
    }
    match serde_json::from_str::<Reply>(reply.trim())? {
        Reply { mcp: Some(r), .. } => Ok(r),
        Reply { answer: Some(Answer::Deny), .. } => bail!("the qwenlake session refused the request"),
        _ => bail!("the qwenlake session sent no result"),
    }
}

/// Server side, run by a qwenlake agent core whose user can answer. `decide` shows the prompt.
/// The listener stops when the `Endpoint` is dropped.
pub struct Endpoint {
    pub addr: String,
    pub token: String,
    task: tokio::task::AbortHandle,
}

impl Endpoint {
    /// The variables for child processes.
    pub fn env(&self) -> [(String, String); 2] {
        [(ENV_ADDR.into(), self.addr.clone()), (ENV_TOKEN.into(), self.token.clone())]
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Binds at once (synchronous, so it can start from non-async setup code); serves on a tokio
/// task, so it must be called inside a tokio runtime.
pub fn listen<F, Fut>(decide: F) -> Result<Endpoint>
where
    F: Fn(Request) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Answer> + Send + 'static,
{
    listen_with_ops(decide, None)
}

/// `listen`, also serving operations on session-held servers with `ops`.
pub fn listen_with_ops<F, Fut>(decide: F, ops: Option<OpHandler>) -> Result<Endpoint>
where
    F: Fn(Request) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Answer> + Send + 'static,
{
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?.to_string();
    let token = random_token()?;
    let expected = token.clone();
    let decide = std::sync::Arc::new(decide);
    let task = tokio::spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else { return };
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(x) => x,
                Err(_) => {
                    // e.g. out of file handles: don't spin.
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                }
            };
            if !peer.ip().is_loopback() {
                continue;
            }
            let (decide, expected, ops) = (decide.clone(), expected.clone(), ops.clone());
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut line = String::new();
                let read = tokio::time::timeout(std::time::Duration::from_secs(5), BufReader::new(r).take(MAX_REQUEST).read_line(&mut line)).await;
                let reply = match (read, serde_json::from_str::<Request>(line.trim())) {
                    (Ok(Ok(_)), Ok(req)) if constant_time_eq(req.token.as_bytes(), expected.as_bytes()) => match (req.op.clone(), &ops) {
                        (Some(op), Some(ops)) => Reply { mcp: Some(ops(op).await), answer: None },
                        (Some(_), None) => Reply { mcp: Some(OpReply::error("this qwenlake holds no MCP servers")), answer: None },
                        (None, _) => Reply { answer: Some(decide(req).await), mcp: None },
                    },
                    _ => Reply { answer: Some(Answer::Deny), mcp: None },
                };
                let mut out = serde_json::to_string(&reply).unwrap_or_default();
                if out.len() > MAX_REPLY + 1024 {
                    let r = Reply { mcp: Some(OpReply::error(format!("the result is too large to pass on ({} MiB; at most {} MiB)", out.len() >> 20, MAX_REPLY >> 20))), answer: None };
                    out = serde_json::to_string(&r).unwrap_or_default();
                }
                out.push('\n');
                let _ = w.write_all(out.as_bytes()).await;
            });
        }
    })
    .abort_handle();
    Ok(Endpoint { addr, token, task })
}

fn random_token() -> Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
    Ok(crate::config::hex(&b))
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn answers_with_the_right_token_and_denies_otherwise() {
        let ep = listen(|req: Request| async move { if req.summary.contains("ok") { Answer::Session } else { Answer::Once } }).unwrap();
        assert!(ep.addr.starts_with("127.0.0.1:"));
        assert_eq!(ask_at(&ep.addr, &ep.token, "call ok", "r", "k").await.unwrap(), Answer::Session);
        assert_eq!(ask_at(&ep.addr, &ep.token, "call", "r", "k").await.unwrap(), Answer::Once);
        assert_eq!(ask_at(&ep.addr, "wrong-token", "call ok", "r", "k").await.unwrap(), Answer::Deny);
        // oversized request: denied, not read forever
        let mut s = tokio::net::TcpStream::connect(&ep.addr).await.unwrap();
        let big = format!("{{\"token\":\"{}\",\"summary\":\"{}\",\"reason\":\"\",\"key\":\"\"}}\n", ep.token, "x".repeat(1_100_000));
        let _ = s.write_all(big.as_bytes()).await;
        let mut reply = String::new();
        let _ = BufReader::new(s).read_line(&mut reply).await;
        assert!(reply.contains("deny"), "{reply}");
    }

    #[tokio::test]
    async fn operations_need_the_token_and_a_handler() {
        use crate::ops::Method;
        let op = Op { server: "cad".into(), method: Method::Tools };
        // without a handler: an error, never a silent pass
        let ep = listen(|_r: Request| async { Answer::Once }).unwrap();
        let r = op_at(&ep.addr, &ep.token, &op).await.unwrap();
        assert!(r.error.unwrap().contains("holds no MCP servers"));
        // with one: the handler sees the operation; a wrong token never reaches it
        let seen: std::sync::Arc<std::sync::Mutex<Vec<Op>>> = Default::default();
        let s2 = seen.clone();
        let handler: OpHandler = std::sync::Arc::new(move |op: Op| {
            s2.lock().unwrap().push(op);
            Box::pin(async { OpReply { value: Some(serde_json::json!(42)), ..Default::default() } })
        });
        let ep = listen_with_ops(|_r: Request| async { Answer::Once }, Some(handler)).unwrap();
        assert_eq!(op_at(&ep.addr, &ep.token, &op).await.unwrap().value, Some(serde_json::json!(42)));
        assert!(op_at(&ep.addr, "wrong-token", &op).await.unwrap_err().to_string().contains("refused"));
        assert_eq!(seen.lock().unwrap().len(), 1);
        // plain questions still work next to operations
        assert_eq!(ask_at(&ep.addr, &ep.token, "s", "r", "k").await.unwrap(), Answer::Once);
    }

    #[test]
    fn constant_time_comparison() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
