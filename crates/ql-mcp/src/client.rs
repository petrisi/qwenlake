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
    service: RunningService<RoleClient, ()>,
    pub server: Server,
    t: Timeouts,
}

/// Environment variables a stdio server may inherit: enough to find programs and per-user
/// folders (uv/npx need them), nothing else (qwenlake's API keys stay out).
const KEEP_ENV: &[&str] = &[
    "PATH", "PATHEXT", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "TEMP", "TMP", "TMPDIR", "HOME", "USERPROFILE", "HOMEDRIVE",
    "HOMEPATH", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "USERNAME", "USER", "LOGNAME", "LANG",
    "LC_ALL", "LC_CTYPE", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "DISPLAY", "WAYLAND_DISPLAY",
    "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS",
];

pub fn minimal_env(configured: &std::collections::BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::env::vars().filter(|(k, _)| KEEP_ENV.iter().any(|keep| keep.eq_ignore_ascii_case(k))).collect();
    for (k, v) in configured {
        out.retain(|(ek, _)| !ek.eq_ignore_ascii_case(k));
        out.push((k.clone(), v.clone()));
    }
    out
}

fn hint(server: &Server) -> String {
    let d = server.describe().to_ascii_lowercase();
    if d.contains("27182") || server.name.to_ascii_lowercase().contains("fusion") {
        " (is Fusion running, with Preferences > General > API > Fusion MCP Server enabled?)".into()
    } else if d.contains("blender") || server.name.to_ascii_lowercase().contains("blender") {
        " (is Blender running with the MCP add-on enabled and its server started?)".into()
    } else {
        String::new()
    }
}

pub async fn connect(server: &Server, t: Timeouts) -> Result<Connection> {
    let name = &server.name;
    let fut = async {
        match &server.transport {
            Transport::Stdio { command, args, env, cwd } => {
                let mut cmd = tokio::process::Command::new(resolve(command));
                cmd.args(args).env_clear().envs(minimal_env(env));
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
                wrap.wrap(process_wrap::tokio::KillOnDrop);
                // Server stderr (logs) goes to ours, so failures are visible but not mixed into results.
                let (transport, _stderr) = rmcp::transport::TokioChildProcess::builder(wrap).stderr(std::process::Stdio::inherit()).spawn()?;
                Ok::<_, anyhow::Error>(().serve(transport).await.map_err(|e| anyhow!("{e}"))?)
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
                Ok(().serve(transport).await.map_err(|e| anyhow!("{e}"))?)
            }
        }
    };
    match tokio::time::timeout(t.connect, fut).await {
        Ok(Ok(service)) => Ok(Connection { service, server: server.clone(), t }),
        Ok(Err(e)) => bail!("MCP server '{name}' not reachable ({}): {e}{}", server.describe(), hint(server)),
        Err(_) => bail!("MCP server '{name}' did not answer within {} s while connecting ({}){}", t.connect.as_secs(), server.describe(), hint(server)),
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
            Ok(Err(e)) => bail!("MCP server '{}' failed during {what}: {e}", self.server.name),
            Err(_) => bail!("MCP server '{}' did not answer within {} s during {what}", self.server.name, d.as_secs()),
        }
    }

    pub fn server_info(&self) -> serde_json::Value {
        serde_json::to_value(self.service.peer_info()).unwrap_or_default()
    }

    pub async fn tools(&self) -> Result<Vec<serde_json::Value>> {
        let tools = self.timed("tools/list", self.t.list, self.service.list_all_tools()).await?;
        Ok(tools.iter().map(|t| serde_json::to_value(t).unwrap_or_default()).collect())
    }

    pub async fn call(&self, tool: &str, args: serde_json::Map<String, serde_json::Value>, timeout: Option<Duration>) -> Result<serde_json::Value> {
        let p = CallToolRequestParams::new(tool.to_string()).with_arguments(args);
        let r = self.timed(&format!("tools/call {tool}"), timeout.unwrap_or(self.t.call), self.service.call_tool(p)).await?;
        Ok(serde_json::to_value(r)?)
    }

    pub async fn resources(&self) -> Result<Vec<serde_json::Value>> {
        let r = self.timed("resources/list", self.t.list, self.service.list_all_resources()).await?;
        Ok(r.iter().map(|x| serde_json::to_value(x).unwrap_or_default()).collect())
    }

    pub async fn read(&self, uri: &str) -> Result<serde_json::Value> {
        let r = self.timed("resources/read", self.t.call, self.service.read_resource(ReadResourceRequestParams::new(uri.to_string()))).await?;
        Ok(serde_json::to_value(r)?)
    }

    pub async fn prompts(&self) -> Result<Vec<serde_json::Value>> {
        let r = self.timed("prompts/list", self.t.list, self.service.list_all_prompts()).await?;
        Ok(r.iter().map(|x| serde_json::to_value(x).unwrap_or_default()).collect())
    }

    pub async fn prompt(&self, name: &str, args: serde_json::Map<String, serde_json::Value>) -> Result<serde_json::Value> {
        let mut p = GetPromptRequestParams::new(name.to_string());
        let strings: serde_json::Map<String, serde_json::Value> = args.into_iter().map(|(k, v)| (k, serde_json::Value::String(v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))).collect();
        p.arguments = Some(strings);
        let r = self.timed("prompts/get", self.t.call, self.service.get_prompt(p)).await?;
        Ok(serde_json::to_value(r)?)
    }

    /// Close the session; the process tree is killed when the transport drops.
    pub async fn close(self) {
        let _ = tokio::time::timeout(Duration::from_secs(5), self.service.cancel()).await;
    }
}
