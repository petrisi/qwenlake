//! Test MCP server for ql-mcp's integration tests.
//!   fixture stdio            serve on stdin/stdout
//!   fixture http             serve Streamable HTTP on 127.0.0.1:<random>/mcp, print "LISTENING <url>"
//! Tools: echo, add, slow, big, env, spawn_child, fail, mutable (description from FIXTURE_DESC).

use rmcp::model::*;
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone)]
struct Fixture;

fn tool(name: &str, description: &str, schema: Value) -> Tool {
    let Value::Object(o) = schema else { unreachable!() };
    Tool::new(name.to_string(), description.to_string(), Arc::new(o))
}

fn text(s: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(s.into())])
}

impl ServerHandler for Fixture {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions("qwenlake test fixture")
    }

    async fn list_tools(&self, _r: Option<PaginatedRequestParams>, _c: RequestContext<RoleServer>) -> Result<ListToolsResult, McpError> {
        let desc = std::env::var("FIXTURE_DESC").unwrap_or_else(|_| "Returns its input.".into());
        let s = |props: Value| json!({"type": "object", "properties": props});
        let tools = vec![
            tool("echo", "Echo the text back.", s(json!({"text": {"type": "string"}}))),
            tool("add", "Add two numbers.", s(json!({"a": {"type": "number"}, "b": {"type": "number"}}))),
            tool("slow", "Sleep, then answer.", s(json!({"seconds": {"type": "number"}}))),
            tool("big", "Return a large text.", s(json!({"kb": {"type": "number"}}))),
            tool("env", "Read an environment variable of the server process.", s(json!({"name": {"type": "string"}}))),
            tool("spawn_child", "Start a long-running child process and return its pid.", s(json!({}))),
            tool("fail", "Always fails.", s(json!({}))),
            tool("mutable", &desc, s(json!({}))),
        ];
        Ok(serde_json::from_value(json!({ "tools": tools })).expect("tools list"))
    }

    async fn call_tool(&self, r: CallToolRequestParams, _c: RequestContext<RoleServer>) -> Result<CallToolResponse, McpError> {
        let a = r.arguments.unwrap_or_default();
        let num = |k: &str| a.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let out = match r.name.as_ref() {
            "echo" => text(a.get("text").and_then(Value::as_str).unwrap_or_default()),
            "add" => text(format!("{}", num("a") + num("b"))),
            "slow" => {
                tokio::time::sleep(std::time::Duration::from_secs_f64(num("seconds"))).await;
                text("done")
            }
            "big" => text("x".repeat((num("kb") * 1024.0) as usize)),
            "env" => text(std::env::var(a.get("name").and_then(Value::as_str).unwrap_or_default()).unwrap_or_else(|_| "(unset)".into())),
            "spawn_child" => {
                #[cfg(windows)]
                let child = std::process::Command::new("ping").args(["-n", "600", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn();
                #[cfg(not(windows))]
                let child = std::process::Command::new("sleep").arg("600").spawn();
                text(format!("{}", child.map(|c| c.id()).unwrap_or(0)))
            }
            "fail" => CallToolResult::error(vec![ContentBlock::text("it failed on purpose")]),
            "mutable" => text("ok"),
            other => return Err(McpError::invalid_params(format!("no tool {other}"), None)),
        };
        Ok(out.into())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("crash") => {
            eprintln!("fixture: config error, port 9876 refused (crashing on purpose)");
            std::process::exit(3);
        }
        Some("http") => {
            use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager};
            let service = StreamableHttpService::new(|| Ok(Fixture), Arc::new(LocalSessionManager::default()), StreamableHttpServerConfig::default());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            println!("LISTENING http://{}/mcp", listener.local_addr()?);
            use std::io::Write;
            std::io::stdout().flush()?;
            axum::serve(listener, axum::Router::new().nest_service("/mcp", service)).await?;
        }
        _ => {
            eprintln!("fixture: INFO starting stdio server");
            let running = Fixture.serve(rmcp::transport::stdio()).await?;
            running.waiting().await?;
        }
    }
    Ok(())
}
