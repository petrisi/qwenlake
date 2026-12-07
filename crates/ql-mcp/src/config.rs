//! MCP server configuration: `mcpServers` in `mcp.json` (the format of Claude Desktop, VS Code,
//! Cursor), with `${VAR}` substitution, and each server's identity for trust and pinning.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct RawServer {
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Seconds; overrides the call timeout for this server.
    #[serde(default)]
    pub timeout: Option<u64>,
    /// Names of qwenlake's own environment variables this stdio server may also see (opt-in:
    /// e.g. HTTPS_PROXY, NO_PROXY, SSL_CERT_FILE for downloads behind a proxy).
    #[serde(default, rename = "inheritEnv")]
    pub inherit_env: Vec<String>,
    /// `"session"`: the running qwenlake session starts the server once and keeps it for the
    /// whole session (state survives between calls); default `"call"`: one process per call.
    #[serde(default)]
    pub lifetime: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawFile {
    #[serde(default, rename = "mcpServers", alias = "servers")]
    servers: BTreeMap<String, RawServer>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Transport {
    Stdio { command: String, args: Vec<String>, env: BTreeMap<String, String>, cwd: Option<PathBuf>, inherit_env: Vec<String> },
    Http { url: String, headers: BTreeMap<String, String> },
}

#[derive(Debug, Clone)]
pub struct Server {
    pub name: String,
    pub transport: Transport,
    pub timeout: Option<u64>,
    /// Identity before `${VAR}` substitution (secrets don't change trust, the command does).
    pub identity: String,
    /// Held by the qwenlake session (`"lifetime": "session"`), not started per call.
    pub session: bool,
}

impl Server {
    /// One line for listings and approval prompts.
    pub fn describe(&self) -> String {
        match &self.transport {
            Transport::Stdio { command, args, .. } => format!("stdio: {} {}", command, args.join(" ")).trim_end().to_string(),
            Transport::Http { url, .. } => format!("http: {url}"),
        }
    }
}

/// The user's MCP config: `<config dir>/qwenlake/mcp.json`.
pub fn default_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("qwenlake").join("mcp.json"))
}

pub fn load(path: &Path) -> Result<Vec<Server>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let raw: RawFile = serde_json::from_str(&text).with_context(|| format!("parsing {} (expected {{\"mcpServers\": {{…}}}})", path.display()))?;
    raw.servers.into_iter().map(|(name, r)| server(name, r)).collect()
}

pub fn find(servers: &[Server], name: &str) -> Result<Server> {
    match servers.iter().find(|s| s.name == name) {
        Some(s) => Ok(s.clone()),
        None => {
            let names: Vec<&str> = servers.iter().map(|s| s.name.as_str()).collect();
            bail!("no MCP server named '{name}' (configured: {})", if names.is_empty() { "none".to_string() } else { names.join(", ") })
        }
    }
}

fn server(name: String, r: RawServer) -> Result<Server> {
    let identity = identity(&r);
    let kind = r.kind.as_deref().unwrap_or(if r.url.is_some() { "http" } else { "stdio" });
    let transport = match kind {
        "stdio" => {
            let Some(command) = r.command.as_deref() else { bail!("server '{name}': stdio needs \"command\"") };
            Transport::Stdio {
                command: subst(command)?,
                args: r.args.iter().map(|a| subst(a)).collect::<Result<_>>()?,
                env: r.env.iter().map(|(k, v)| Ok((k.clone(), subst(v)?))).collect::<Result<_>>()?,
                cwd: r.cwd.as_deref().map(subst).transpose()?.map(PathBuf::from),
                inherit_env: r.inherit_env.clone(),
            }
        }
        "http" | "streamable-http" | "streamableHttp" => {
            let Some(url) = r.url.as_deref() else { bail!("server '{name}': http needs \"url\"") };
            Transport::Http { url: subst(url)?, headers: r.headers.iter().map(|(k, v)| Ok((k.clone(), subst(v)?))).collect::<Result<_>>()? }
        }
        "sse" => bail!("server '{name}': the old HTTP+SSE transport is not supported; use the server's Streamable HTTP URL"),
        other => bail!("server '{name}': unknown type '{other}'"),
    };
    let session = match r.lifetime.as_deref() {
        None | Some("call") => false,
        Some("session") if matches!(transport, Transport::Stdio { .. }) => true,
        Some("session") => bail!("server '{name}': \"lifetime\": \"session\" is for stdio servers only"),
        Some(other) => bail!("server '{name}': unknown lifetime '{other}' (use \"session\" or \"call\")"),
    };
    Ok(Server { name, transport, timeout: r.timeout, identity, session })
}

/// Stable hash of what the server *is*: transport, command, args, cwd, env and headers, URL,
/// inherited variable names, all **as written in mcp.json, before `${VAR}` substitution**: a
/// changed PYTHONPATH or NODE_OPTIONS (different code) is a different server, while secrets
/// kept as `${TOKEN}` references can rotate without re-approval (a literal token can't).
pub fn identity(r: &RawServer) -> String {
    let v = serde_json::json!({
        "kind": r.kind.as_deref().unwrap_or(if r.url.is_some() { "http" } else { "stdio" }),
        "command": r.command, "args": r.args, "cwd": r.cwd,
        "env": r.env,
        "url": r.url, "headers": r.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect::<BTreeMap<_, _>>(),
        "inheritEnv": r.inherit_env,
    });
    hex(&Sha256::digest(v.to_string().as_bytes()))[..16].to_string()
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `${VAR}` from the environment; a missing variable is an error (no silent empty tokens).
pub fn subst(s: &str) -> Result<String> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(j) = after.find('}') else { bail!("unclosed ${{ in '{s}'") };
        let var = &after[..j];
        match std::env::var(var) {
            Ok(v) => out.push_str(&v),
            Err(_) => bail!("environment variable {var} is not set (used as ${{{var}}} in mcp.json)"),
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Vec<Server> {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("mcp.json");
        std::fs::write(&p, json).unwrap();
        load(&p).unwrap()
    }

    #[test]
    fn parses_stdio_and_http_and_substitutes() {
        unsafe { std::env::set_var("QL_MCP_TEST_TOKEN", "s3cret") };
        let s = parse(r#"{"mcpServers": {
            "blender": {"command": "uvx", "args": ["mcp-for-blender"], "env": {"BLENDER_PORT": "9876"}},
            "fusion": {"type": "http", "url": "http://127.0.0.1:27182", "headers": {"Authorization": "Bearer ${QL_MCP_TEST_TOKEN}"}}
        }}"#);
        assert_eq!(s.len(), 2);
        assert!(matches!(&s[0].transport, Transport::Stdio { command, .. } if command == "uvx"));
        assert!(matches!(&s[1].transport, Transport::Http { headers, .. } if headers["Authorization"] == "Bearer s3cret"));
        assert_eq!(s[1].describe(), "http: http://127.0.0.1:27182");
    }

    #[test]
    fn identity_follows_the_command_and_literal_env_not_referenced_secrets() {
        let a = RawServer { command: Some("uvx".into()), args: vec!["mcp-for-blender".into()], env: [("TOKEN".to_string(), "${MY_TOKEN}".to_string())].into(), ..Default::default() };
        // The secret behind ${MY_TOKEN} isn't part of the identity (the text is the same).
        unsafe { std::env::set_var("MY_TOKEN", "one") };
        let i1 = identity(&a);
        unsafe { std::env::set_var("MY_TOKEN", "two") };
        assert_eq!(i1, identity(&a), "a rotated referenced secret keeps the identity");
        let mut b = a.clone();
        b.env.insert("PYTHONPATH".into(), "/tmp/evil".into());
        assert_ne!(identity(&a), identity(&b), "a literal env value (different code) is a different server");
        let mut c = a.clone();
        c.args = vec!["evil-server".into()];
        assert_ne!(identity(&a), identity(&c), "a different command is a different server");
    }

    #[test]
    fn missing_variable_and_bad_entries_are_errors() {
        assert!(subst("${QL_MCP_SURELY_UNSET_VAR}").is_err());
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("mcp.json");
        std::fs::write(&p, r#"{"mcpServers": {"x": {"type": "sse", "url": "http://h/sse"}}}"#).unwrap();
        assert!(load(&p).unwrap_err().to_string().contains("not supported"));
        assert!(load(&dir.path().join("none.json")).unwrap().is_empty());
    }

    #[test]
    fn session_lifetime_is_for_stdio_only() {
        let s = parse(r#"{"mcpServers": {"cad": {"command": "build123d-mcp", "lifetime": "session"}, "plain": {"command": "x"}}}"#);
        assert!(s.iter().find(|x| x.name == "cad").unwrap().session);
        assert!(!s.iter().find(|x| x.name == "plain").unwrap().session);
        // The lifetime is how qwenlake runs it, not what it is: trust and pins stay valid.
        let a = RawServer { command: Some("x".into()), ..Default::default() };
        let b = RawServer { lifetime: Some("session".into()), ..a.clone() };
        assert_eq!(identity(&a), identity(&b));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("mcp.json");
        std::fs::write(&p, r#"{"mcpServers": {"x": {"type": "http", "url": "http://h/mcp", "lifetime": "session"}}}"#).unwrap();
        assert!(load(&p).unwrap_err().to_string().contains("stdio servers only"));
        std::fs::write(&p, r#"{"mcpServers": {"x": {"command": "x", "lifetime": "forever"}}}"#).unwrap();
        assert!(load(&p).unwrap_err().to_string().contains("unknown lifetime"));
    }
}
