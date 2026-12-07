//! Approval channel between `qwenlake mcp` (a child of the shell tool) and the running qwenlake,
//! whose UI shows the prompt. The parent listens on 127.0.0.1 (random port) and gives children
//! `QWENLAKE_APPROVAL` (address) and `QWENLAKE_APPROVAL_TOKEN`. One JSON request per connection,
//! size-limited; the token is compared in constant time.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

pub const ENV_ADDR: &str = "QWENLAKE_APPROVAL";
pub const ENV_TOKEN: &str = "QWENLAKE_APPROVAL_TOKEN";
const MAX_REQUEST: u64 = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub token: String,
    /// What the prompt shows, e.g. "MCP blender › get_scene_info {}".
    pub summary: String,
    /// Why it is asked (untrusted server, changed tool definition…), may contain a diff.
    pub reason: String,
    /// Session-approval key ("a" answers apply to the same key for the rest of the session).
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Once,
    Session,
    Deny,
}

#[derive(Debug, Serialize, Deserialize)]
struct Reply {
    answer: Answer,
}

/// Client side: ask the running qwenlake. `None` when there is no approval channel.
pub async fn ask(summary: &str, reason: &str, key: &str) -> Option<Result<Answer>> {
    let addr = std::env::var(ENV_ADDR).ok()?;
    let token = std::env::var(ENV_TOKEN).ok()?;
    Some(ask_at(&addr, &token, summary, reason, key).await)
}

pub async fn ask_at(addr: &str, token: &str, summary: &str, reason: &str, key: &str) -> Result<Answer> {
    let mut s = tokio::net::TcpStream::connect(addr).await.with_context(|| format!("approval channel {addr} not reachable"))?;
    let req = Request { token: token.into(), summary: summary.into(), reason: reason.into(), key: key.into() };
    let mut line = serde_json::to_string(&req)?;
    line.push('\n');
    s.write_all(line.as_bytes()).await?;
    let mut reply = String::new();
    BufReader::new(s).take(4096).read_line(&mut reply).await?;
    if reply.trim().is_empty() {
        bail!("the approval channel closed without an answer");
    }
    Ok(serde_json::from_str::<Reply>(reply.trim())?.answer)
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
            let (decide, expected) = (decide.clone(), expected.clone());
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut line = String::new();
                let read = tokio::time::timeout(std::time::Duration::from_secs(5), BufReader::new(r).take(MAX_REQUEST).read_line(&mut line)).await;
                let answer = match (read, serde_json::from_str::<Request>(line.trim())) {
                    (Ok(Ok(_)), Ok(req)) if constant_time_eq(req.token.as_bytes(), expected.as_bytes()) => decide(req).await,
                    _ => Answer::Deny,
                };
                let _ = w.write_all(format!("{}\n", serde_json::to_string(&Reply { answer }).unwrap_or_default()).as_bytes()).await;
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
        let big = format!("{{\"token\":\"{}\",\"summary\":\"{}\",\"reason\":\"\",\"key\":\"\"}}\n", ep.token, "x".repeat(70_000));
        let _ = s.write_all(big.as_bytes()).await;
        let mut reply = String::new();
        let _ = BufReader::new(s).read_line(&mut reply).await;
        assert!(reply.contains("deny"), "{reply}");
    }

    #[test]
    fn constant_time_comparison() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
