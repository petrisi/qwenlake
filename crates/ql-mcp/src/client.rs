//! Connect to one server, do one operation, disconnect. stdio servers get a minimal environment
//! and run in a job object (Windows) / process group (Unix) so the whole tree dies with us.

use crate::config::{Server, Transport};
use anyhow::{Result, anyhow, bail};
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, GetPromptRequestParams, ReadResourceRequestParams};
use rmcp::service::{RoleClient, RunningService};
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub connect: Duration,
    pub list: Duration,
    pub call: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self { connect: Duration::from_secs(20), list: Duration::from_secs(30), call: Duration::from_secs(120) }
    }
}

pub struct Connection {
    service: Option<RunningService<RoleClient, ()>>,
    pub server: Server,
    t: Timeouts,
    /// stdio: where the server's stderr (its log) goes; its tail is shown when something fails.
    log: Option<std::path::PathBuf>,
    /// Unix: the stdio server's process group, signalled on drop even when its leader has
    /// already exited (a server that exits on EOF leaves its children in the group).
    #[cfg(unix)]
    pgid: Option<i32>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pg) = self.pgid {
            kill_group(pg);
        }
    }
}

/// SIGTERM the group, give it a moment, then SIGKILL; "no such process" is fine.
#[cfg(unix)]
pub fn kill_group(pgid: i32) {
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    let pg = Pid::from_raw(pgid);
    if killpg(pg, Signal::SIGTERM).is_ok() {
        std::thread::sleep(Duration::from_millis(200));
        let _ = killpg(pg, Signal::SIGKILL);
    }
}

/// Environment variables a stdio server may inherit: enough to find programs and per-user
/// folders (uv/npx need them), nothing else (qwenlake's API keys stay out).
const KEEP_ENV: &[&str] = &[
    "PATH", "PATHEXT", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "TEMP", "TMP", "TMPDIR", "HOME", "USERPROFILE", "HOMEDRIVE",
    "HOMEPATH", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "USERNAME", "USER", "LOGNAME", "LANG",
    "LC_ALL", "LC_CTYPE", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "DISPLAY", "WAYLAND_DISPLAY",
    "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS",
];

pub fn minimal_env(configured: &std::collections::BTreeMap<String, String>, inherit: &[String]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> =
        std::env::vars().filter(|(k, _)| KEEP_ENV.iter().any(|keep| keep.eq_ignore_ascii_case(k)) || inherit.iter().any(|i| i.eq_ignore_ascii_case(k))).collect();
    for (k, v) in configured {
        out.retain(|(ek, _)| !ek.eq_ignore_ascii_case(k));
        out.push((k.clone(), v.clone()));
    }
    out
}

fn hint(server: &Server) -> String {
    let d = server.describe().to_ascii_lowercase();
    if d.contains("27182") || server.name.to_ascii_lowercase().contains("fusion") {
        " (is Fusion running with its MCP server enabled in Preferences, and is the URL http://127.0.0.1:<port>/mcp?)".into()
    } else if d.contains("blender") || server.name.to_ascii_lowercase().contains("blender") {
        " (is Blender running with the MCP add-on enabled and its server started?)".into()
    } else {
        String::new()
    }
}

/// Where server logs go: the session's artifacts folder, or (outside a session) a per-user
/// folder, never the shared temp folder.
pub fn default_log_dir() -> std::path::PathBuf {
    match std::env::var_os("QWENLAKE_ARTIFACTS") {
        Some(d) => std::path::PathBuf::from(d),
        None => dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("qwenlake").join("artifacts").join("mcp"),
    }
}

/// A new log file `mcp-<server>-<pid>.log` in `dir` (0700 on Unix), opened with create_new so an
/// existing file or link is never followed or truncated; another name if that one exists.
fn open_log(dir: &std::path::Path, server: &Server) -> Option<(std::path::PathBuf, std::fs::File)> {
    std::fs::create_dir_all(dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let safe: String = server.name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let pid = std::process::id();
    for n in 0..20 {
        let name = if n == 0 { format!("mcp-{safe}-{pid}.log") } else { format!("mcp-{safe}-{pid}-{n}.log") };
        let path = dir.join(name);
        if let Ok(f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            return Some((path, f));
        }
    }
    None
}

/// The last lines of the server's log, for an error message ("" when there is nothing).
pub fn log_tail(log: Option<&std::path::Path>, lines: usize) -> String {
    let Some(p) = log else { return String::new() };
    let Ok(text) = std::fs::read_to_string(p) else { return String::new() };
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if all.is_empty() {
        return String::new();
    }
    let tail = &all[all.len().saturating_sub(lines)..];
    format!("
last lines of the server's log ({}):
{}", p.display(), tail.join("
"))
}

pub async fn connect(server: &Server, t: Timeouts) -> Result<Connection> {
    connect_with_log_dir(server, t, &default_log_dir()).await
}

pub async fn connect_with_log_dir(server: &Server, t: Timeouts, log_dir: &std::path::Path) -> Result<Connection> {
    let name = &server.name;
    let opened = if matches!(server.transport, Transport::Stdio { .. }) { open_log(log_dir, server) } else { None };
    let log = opened.as_ref().map(|(p, _)| p.clone());
    let log_file = opened.map(|(_, f)| f);
    let fut = async {
        match &server.transport {
            Transport::Stdio { command, args, env, cwd, inherit_env } => {
                let mut cmd = tokio::process::Command::new(resolve(command));
                cmd.args(args).env_clear().envs(minimal_env(env, inherit_env));
                if let Some(d) = cwd {
                    cmd.current_dir(d);
                }
                let mut wrap = process_wrap::tokio::CommandWrap::from(cmd);
                #[cfg(windows)]
                {
                    wrap.wrap(process_wrap::tokio::JobObject);
                    wrap.wrap(process_wrap::tokio::CreationFlags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW));
                }
                #[cfg(unix)]
                wrap.wrap(process_wrap::tokio::ProcessGroup::leader());
                // If qwenlake dies without cleaning up (killed, crashed), the kernel sends the
                // server SIGTERM (it is started from a runtime worker thread, which lives as long as
                // qwenlake's runtime). Its own children see their stdin close, as on other Unixes;
                // on Windows the job object (kill on close) ends them all.
                #[cfg(target_os = "linux")]
                wrap.wrap(process_wrap::tokio::PropagateThreadDeath::default());
                wrap.wrap(process_wrap::tokio::KillOnDrop);
                // Server stderr (its log) goes to a file, not into the agent's output; the tail is
                // shown when connecting or a call fails.
                let (transport, stderr) = rmcp::transport::TokioChildProcess::builder(wrap).stderr(std::process::Stdio::piped()).spawn()?;
                if let (Some(mut err), Some(file)) = (stderr, log_file) {
                    tokio::spawn(async move {
                        let mut f = tokio::fs::File::from_std(file);
                        let _ = tokio::io::copy(&mut err, &mut f).await;
                    });
                }
                // The leader's pid is the group id (ProcessGroup::leader()).
                let pgid = transport.id().map(|p| p as i32);
                let r = ().serve(transport).await;
                #[cfg(unix)]
                if let (true, Some(pg)) = (r.is_err(), pgid) {
                    kill_group(pg);
                }
                Ok::<_, anyhow::Error>((r.map_err(|e| anyhow!("{e}"))?, pgid))
            }
            Transport::Http { url, headers } => {
                use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
                let mut cfg = StreamableHttpClientTransportConfig::with_uri(url.as_str());
                for (k, v) in headers {
                    if k.eq_ignore_ascii_case("authorization") {
                        cfg.auth_header = Some(v.strip_prefix("Bearer ").unwrap_or(v).to_string());
                    } else {
                        cfg.custom_headers.insert(http::HeaderName::from_bytes(k.as_bytes())?, http::HeaderValue::from_str(v)?);
                    }
                }
                let transport = rmcp::transport::StreamableHttpClientTransport::with_client(reqwest::Client::new(), cfg);
                Ok((().serve(transport).await.map_err(|e| anyhow!("{e}"))?, None))
            }
        }
    };
    match tokio::time::timeout(t.connect, fut).await {
        #[cfg(unix)]
        Ok(Ok((service, pgid))) => Ok(Connection { service: Some(service), server: server.clone(), t, log, pgid }),
        #[cfg(not(unix))]
        Ok(Ok((service, _pgid))) => Ok(Connection { service: Some(service), server: server.clone(), t, log }),
        Ok(Err(e)) => {
            tokio::time::sleep(Duration::from_millis(200)).await; // let the log copy catch up
            bail!("MCP server '{name}' not reachable ({}): {e}{}{}", server.describe(), hint(server), log_tail(log.as_deref(), 15))
        }
        Err(_) => bail!("MCP server '{name}' did not answer within {} s while connecting ({}){}{}", t.connect.as_secs(), server.describe(), hint(server), log_tail(log.as_deref(), 15)),
    }
}

/// On Windows, `npx`, `uvx` etc. are often `.cmd`/`.exe` found via PATHEXT; spawning needs the full name.
fn resolve(command: &str) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let p = std::path::Path::new(command);
        if p.extension().is_none() && p.components().count() == 1 {
            let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
                for ext in exts.split(';').filter(|e| !e.is_empty()) {
                    let c = dir.join(format!("{command}{}", ext.to_ascii_lowercase()));
                    if c.is_file() {
                        return c;
                    }
                }
            }
        }
    }
    std::path::PathBuf::from(command)
}

impl Connection {
    async fn timed<T>(&self, what: &str, d: Duration, f: impl std::future::Future<Output = Result<T, rmcp::ServiceError>>) -> Result<T> {
        match tokio::time::timeout(d, f).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => bail!("MCP server '{}' failed during {what}: {e}{}", self.server.name, log_tail(self.log.as_deref(), 15)),
            Err(_) => bail!("MCP server '{}' did not answer within {} s during {what}{}", self.server.name, d.as_secs(), log_tail(self.log.as_deref(), 15)),
        }
    }

    /// The server process still answers (its transport is open).
    pub fn is_alive(&self) -> bool {
        self.service.as_ref().is_some_and(|s| !s.is_closed() && !s.is_transport_closed())
    }

    /// The stdio server's log file.
    pub fn log(&self) -> Option<&std::path::Path> {
        self.log.as_deref()
    }

    pub fn server_info(&self) -> serde_json::Value {
        serde_json::to_value(self.svc().peer_info()).unwrap_or_default()
    }

    pub async fn tools(&self) -> Result<Vec<serde_json::Value>> {
        let tools = self.timed("tools/list", self.t.list, self.svc().list_all_tools()).await?;
        Ok(tools.iter().map(|t| serde_json::to_value(t).unwrap_or_default()).collect())
    }

    pub async fn call(&self, tool: &str, args: serde_json::Map<String, serde_json::Value>, timeout: Option<Duration>) -> Result<serde_json::Value> {
        let p = CallToolRequestParams::new(tool.to_string()).with_arguments(args);
        let r = self.timed(&format!("tools/call {tool}"), timeout.unwrap_or(self.t.call), self.svc().call_tool(p)).await?;
        Ok(serde_json::to_value(r)?)
    }

    pub async fn resources(&self) -> Result<Vec<serde_json::Value>> {
        let r = self.timed("resources/list", self.t.list, self.svc().list_all_resources()).await?;
        Ok(r.iter().map(|x| serde_json::to_value(x).unwrap_or_default()).collect())
    }

    pub async fn read(&self, uri: &str) -> Result<serde_json::Value> {
        let r = self.timed("resources/read", self.t.call, self.svc().read_resource(ReadResourceRequestParams::new(uri.to_string()))).await?;
        Ok(serde_json::to_value(r)?)
    }

    pub async fn prompts(&self) -> Result<Vec<serde_json::Value>> {
        let r = self.timed("prompts/list", self.t.list, self.svc().list_all_prompts()).await?;
        Ok(r.iter().map(|x| serde_json::to_value(x).unwrap_or_default()).collect())
    }

    pub async fn prompt(&self, name: &str, args: serde_json::Map<String, serde_json::Value>) -> Result<serde_json::Value> {
        let mut p = GetPromptRequestParams::new(name.to_string());
        let strings: serde_json::Map<String, serde_json::Value> = args.into_iter().map(|(k, v)| (k, serde_json::Value::String(v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))).collect();
        p.arguments = Some(strings);
        let r = self.timed("prompts/get", self.t.call, self.svc().get_prompt(p)).await?;
        Ok(serde_json::to_value(r)?)
    }

    /// Close the session; the process tree is killed when the transport drops.
    pub async fn close(mut self) {
        if let Some(svc) = self.service.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), svc.cancel()).await;
        }
        // Drop then kills the process group (Unix); the job object closes with the transport (Windows).
    }

    fn svc(&self) -> &RunningService<RoleClient, ()> {
        self.service.as_ref().expect("connection already closed")
    }
}
