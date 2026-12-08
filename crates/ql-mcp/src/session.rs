//! Servers the qwenlake session holds (`"lifetime": "session"` in mcp.json): started on first
//! approved use, kept connected for the whole session (so a stateful server — a CAD model, a
//! REPL — keeps its state between `qwenlake mcp` calls), and stopped when the session ends.
//! One pool per session, shared with its subagents. `qwenlake mcp` reaches it through the
//! approval channel; the gate runs here, not in the requesting process.

use crate::approval::OpReply;
use crate::client::{self, Connection};
use crate::config;
use crate::ops::{self, Ask, Method, Op, Outcome};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

type Notify = Arc<dyn Fn(String) + Send + Sync>;

/// How long a session-held server may take to start and answer `initialize`.
pub const SESSION_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

struct Held {
    identity: String,
    conn: Connection,
}

pub struct Pool {
    cfg_path: PathBuf,
    trust_path: PathBuf,
    log_dir: PathBuf,
    /// One slot per server name; the slot's lock serialises the operations on that server
    /// (a stateful server depends on their order).
    slots: std::sync::Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<Option<Held>>>>>,
    notify: Option<Notify>,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool").field("cfg_path", &self.cfg_path).field("servers", &self.slots.lock().map(|s| s.keys().cloned().collect::<Vec<_>>()).unwrap_or_default()).finish()
    }
}

impl Pool {
    /// The user's mcp.json and trust file. Only these: a request can't point the session at
    /// another config. Server logs go to `log_dir` (the session's artifacts folder).
    pub fn new(log_dir: PathBuf, notify: Option<Notify>) -> Option<Arc<Self>> {
        Some(Self::with_paths(config::default_path()?, crate::trust::default_path()?, log_dir, notify))
    }

    pub fn with_paths(cfg_path: PathBuf, trust_path: PathBuf, log_dir: PathBuf, notify: Option<Notify>) -> Arc<Self> {
        Arc::new(Self { cfg_path, trust_path, log_dir, slots: Default::default(), notify })
    }

    fn note(&self, notes: &mut Vec<String>, msg: String) {
        if let Some(n) = &self.notify {
            n(msg.clone());
        }
        notes.push(msg);
    }

    fn slot(&self, name: &str) -> Arc<tokio::sync::Mutex<Option<Held>>> {
        self.slots.lock().unwrap().entry(name.to_string()).or_default().clone()
    }

    /// Names of the servers running now.
    pub async fn running(&self) -> Vec<String> {
        let slots: Vec<(String, Arc<tokio::sync::Mutex<Option<Held>>>)> = self.slots.lock().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut out = vec![];
        for (name, slot) in slots {
            // A server busy with a call is running; don't wait for it.
            match slot.try_lock() {
                Ok(g) if g.as_ref().is_some_and(|h| h.conn.is_alive()) => out.push(name),
                Ok(_) => {}
                Err(_) => out.push(name),
            }
        }
        out
    }

    /// Run one operation for a requester whose user is asked with `ask`.
    pub async fn handle(&self, op: Op, ask: &Ask) -> OpReply {
        match self.handle_inner(op, ask).await {
            Ok(r) => r,
            Err(e) => OpReply::error(format!("{e:#}")),
        }
    }

    async fn handle_inner(&self, op: Op, ask: &Ask) -> anyhow::Result<OpReply> {
        if op.method == Method::Status {
            return Ok(OpReply { value: Some(serde_json::json!(self.running().await)), ..Default::default() });
        }
        let servers = config::load(&self.cfg_path)?;
        let s = config::find(&servers, &op.server)?;
        if !s.session {
            anyhow::bail!("MCP server '{}' is not held by the session (no \"lifetime\": \"session\" in {})", s.name, self.cfg_path.display());
        }
        let mut notes = vec![];
        if op.method == Method::Stop {
            let slot = self.slot(&s.name);
            let held = slot.lock().await.take();
            let msg = match held {
                Some(h) => {
                    h.conn.close().await;
                    format!("stopped MCP server '{}'; its state is gone (the next call starts it fresh)", s.name)
                }
                None => format!("MCP server '{}' was not running", s.name),
            };
            self.note(&mut notes, msg);
            return Ok(OpReply { value: Some(serde_json::Value::Null), notes, ..Default::default() });
        }
        if !ops::gate(ask, &s, &self.trust_path, &op.summary()).await? {
            return Ok(OpReply { denied: true, notes: vec![ops::denied(&op.summary())], ..Default::default() });
        }
        let slot = self.slot(&s.name);
        let mut guard = slot.lock().await;
        if let Some(h) = guard.take() {
            if !h.conn.is_alive() {
                // Never restart silently: the agent must know the state is gone.
                let tail = client::log_tail(h.conn.log(), 15);
                drop(h);
                anyhow::bail!("MCP server '{}' has exited since the last call; its state is lost. Run the command again to start it fresh.{tail}", s.name);
            }
            if h.identity != s.identity {
                h.conn.close().await;
                self.note(&mut notes, format!("mcp.json changed the entry for MCP server '{}': restarted it; its earlier state is gone", s.name));
            } else {
                *guard = Some(h);
            }
        }
        if guard.is_none() {
            // The connection outlives this operation, so its default call timeout comes from
            // mcp.json only: a `--timeout` of the call that happens to start the server applies
            // to that call alone (ops::execute passes it per call).
            let mut t = client::Timeouts::default();
            if let Some(secs) = s.timeout {
                t.call = std::time::Duration::from_secs(secs);
            }
            // Started once per session, so allow a slow first start: heavy Python servers took
            // 42 s on a cold Windows start (antivirus scanning a new environment).
            t.connect = SESSION_CONNECT_TIMEOUT;
            let conn = client::connect_with_log_dir(&s, t, &self.log_dir).await?;
            self.note(&mut notes, format!("started MCP server '{}' for this session ({}); it keeps its state until the session ends or `qwenlake mcp stop {}`", s.name, s.describe(), s.name));
            *guard = Some(Held { identity: s.identity.clone(), conn });
        }
        let held = guard.as_ref().expect("connected above");
        let r = ops::execute(ask, &op, &s, &held.conn, &self.trust_path).await;
        if !held.conn.is_alive() {
            *guard = None;
            let lost = format!("MCP server '{}' exited during the operation; its state is lost (the next call starts it fresh)", s.name);
            return Ok(match r {
                Err(e) => OpReply::error(format!("{e:#}\n{lost}")),
                Ok(_) => OpReply::error(lost),
            });
        }
        Ok(match r? {
            Outcome::Done(v) => OpReply { value: Some(v), notes, ..Default::default() },
            Outcome::Denied(m) => {
                notes.push(m);
                OpReply { denied: true, notes, ..Default::default() }
            }
        })
    }

    /// Stop every server (end of the session). Dropping the pool does the same, less gently.
    pub async fn shutdown(&self) {
        let slots: Vec<_> = std::mem::take(&mut *self.slots.lock().unwrap()).into_values().collect();
        for slot in slots {
            if let Some(h) = slot.lock().await.take() {
                h.conn.close().await;
            }
        }
    }
}
