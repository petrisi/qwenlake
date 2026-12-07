//! Integration tests against examples/fixture.rs (built by `cargo test`).

use ql_mcp::client::{Timeouts, connect};
use ql_mcp::config::{Server, Transport};
use std::time::Duration;

fn fixture_exe() -> std::path::PathBuf {
    // The test binary lives somewhere under target/<profile>/ (deps/ or, with Cargo's newer
    // build-dir layout, build/<crate>/<hash>/…); the example is in target/<profile>/examples/.
    let name = if cfg!(windows) { "fixture.exe" } else { "fixture" };
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|a| a.join("examples").join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("examples/{name} not found above {}", exe.display()))
}

fn stdio(env: &[(&str, &str)]) -> Server {
    Server {
        name: "fixture".into(),
        transport: Transport::Stdio {
            command: fixture_exe().display().to_string(),
            args: vec!["stdio".into()],
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            cwd: None,
            inherit_env: vec![],
        },
        timeout: None,
        identity: "test".into(),
        session: false,
    }
}

fn args(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn text_of(r: &serde_json::Value) -> String {
    r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("")
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    } else {
        std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().map(|s| s.success()).unwrap_or(false)
    }
}

#[tokio::test]
async fn stdio_tools_calls_errors_and_minimal_env() {
    assert!(fixture_exe().is_file(), "fixture not built at {}", fixture_exe().display());
    unsafe { std::env::set_var("QWENLAKE_API_KEY", "must-not-leak") };
    let c = connect(&stdio(&[("FIXTURE_CONFIGURED", "yes")]), Timeouts::default()).await.unwrap();
    let tools = c.tools().await.unwrap();
    assert_eq!(tools.len(), 10, "{tools:?}");
    assert!(tools.iter().any(|t| t["name"] == "echo" && t["inputSchema"]["properties"]["text"].is_object()));
    assert_eq!(text_of(&c.call("echo", args(serde_json::json!({"text": "Säätiö"})), None).await.unwrap()), "Säätiö");
    assert_eq!(text_of(&c.call("add", args(serde_json::json!({"a": 2, "b": 40})), None).await.unwrap()), "42");
    let fail = c.call("fail", Default::default(), None).await.unwrap();
    assert_eq!(fail["isError"], true, "{fail}");
    assert_eq!(text_of(&c.call("env", args(serde_json::json!({"name": "QWENLAKE_API_KEY"})), None).await.unwrap()), "(unset)");
    assert_eq!(text_of(&c.call("env", args(serde_json::json!({"name": "FIXTURE_CONFIGURED"})), None).await.unwrap()), "yes");
    assert_ne!(text_of(&c.call("env", args(serde_json::json!({"name": "PATH"})), None).await.unwrap()), "(unset)");
    c.close().await;
}

#[tokio::test]
async fn call_timeout_names_the_phase() {
    let c = connect(&stdio(&[]), Timeouts::default()).await.unwrap();
    let e = c.call("slow", args(serde_json::json!({"seconds": 10})), Some(Duration::from_secs(1))).await.unwrap_err().to_string();
    assert!(e.contains("did not answer within 1 s during tools/call slow"), "{e}");
    c.close().await;
}

#[tokio::test]
async fn disconnect_kills_the_whole_process_tree() {
    let c = connect(&stdio(&[]), Timeouts::default()).await.unwrap();
    let pid: u32 = text_of(&c.call("spawn_child", Default::default(), None).await.unwrap()).parse().unwrap();
    assert!(pid > 0 && alive(pid), "grandchild {pid} not started");
    c.close().await;
    let mut gone = false;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if !alive(pid) {
            gone = true;
            break;
        }
    }
    assert!(gone, "grandchild {pid} survived the disconnect");
}

#[tokio::test]
async fn streamable_http() {
    let mut child = tokio::process::Command::new(fixture_exe()).arg("http").stdout(std::process::Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    let mut line = String::new();
    use tokio::io::AsyncBufReadExt;
    tokio::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).await.unwrap();
    let url = line.trim().strip_prefix("LISTENING ").unwrap().to_string();
    let s = Server { name: "fixture-http".into(), transport: Transport::Http { url, headers: Default::default() }, timeout: None, identity: "t".into(), session: false };
    let c = connect(&s, Timeouts::default()).await.unwrap();
    assert_eq!(c.tools().await.unwrap().len(), 10);
    assert_eq!(text_of(&c.call("add", args(serde_json::json!({"a": 1, "b": 2})), None).await.unwrap()), "3");
    c.close().await;
    child.kill().await.ok();
}

#[tokio::test]
async fn unreachable_server_has_a_helpful_error() {
    let s = Server { name: "fusion".into(), transport: Transport::Http { url: "http://127.0.0.1:9/mcp".into(), headers: Default::default() }, timeout: None, identity: "t".into(), session: false };
    let t = Timeouts { connect: Duration::from_secs(5), ..Default::default() };
    let e = connect(&s, t).await.err().expect("must fail").to_string();
    assert!(e.contains("fusion") && (e.contains("not reachable") || e.contains("did not answer")) && e.contains("is Fusion running"), "{e}");
}

#[tokio::test]
async fn server_log_goes_to_a_file_and_its_tail_into_errors() {
    let dir = tempfile::tempdir().unwrap();
    // a working server: its stderr lands in <dir>/mcp-<name>-<pid>.log
    let c = ql_mcp::client::connect_with_log_dir(&stdio(&[]), Timeouts::default(), dir.path()).await.unwrap();
    c.tools().await.unwrap();
    c.close().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let log = std::fs::read_to_string(dir.path().join(format!("mcp-fixture-{}.log", std::process::id()))).unwrap();
    assert!(log.contains("INFO starting stdio server"), "{log}");
    // a second connection in the same process gets its own file, never truncating the first
    let mut s = stdio(&[]);
    if let Transport::Stdio { args, .. } = &mut s.transport {
        *args = vec!["crash".into()];
    }
    let e = ql_mcp::client::connect_with_log_dir(&s, Timeouts { connect: Duration::from_secs(10), ..Default::default() }, dir.path()).await.err().expect("must fail").to_string();
    assert!(e.contains("not reachable") && e.contains("port 9876 refused") && e.contains(&format!("mcp-fixture-{}-1.log", std::process::id())), "{e}");
    assert!(std::fs::read_to_string(dir.path().join(format!("mcp-fixture-{}.log", std::process::id()))).unwrap().contains("INFO starting"));
}

#[test]
fn log_files_are_new_files_in_a_private_folder() {
    // outside a session: per-user folder, not the shared temp folder
    unsafe { std::env::remove_var("QWENLAKE_ARTIFACTS") };
    let d = ql_mcp::client::default_log_dir();
    assert_ne!(d, std::env::temp_dir());
    assert!(d.ends_with(std::path::Path::new("qwenlake").join("artifacts").join("mcp")), "{}", d.display());
}
