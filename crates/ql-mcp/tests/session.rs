//! Session-held servers ("lifetime": "session") against examples/fixture.rs.

use ql_mcp::approval::{self, Answer, OpReply};
use ql_mcp::ops::{Ask, Method, Op};
use ql_mcp::session::Pool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn fixture_exe() -> std::path::PathBuf {
    let name = if cfg!(windows) { "fixture.exe" } else { "fixture" };
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|a| a.join("examples").join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("examples/{name} not found above {}", exe.display()))
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    } else {
        std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().map(|s| s.success()).unwrap_or(false)
    }
}

async fn gone_soon(pid: u32) -> bool {
    for _ in 0..100 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// mcp.json with the fixture as "cad" (session-held) and "plain" (per call); `extra` changes
/// the entry (and so its identity).
fn write_cfg(path: &std::path::Path, extra: &str) {
    let fx = fixture_exe().display().to_string();
    let v = serde_json::json!({"mcpServers": {
        "cad": {"command": fx, "args": ["stdio"], "lifetime": "session", "env": {"EXTRA": extra}},
        "plain": {"command": fx, "args": ["stdio"]},
    }});
    std::fs::write(path, v.to_string()).unwrap();
}

struct Asker {
    asked: Arc<Mutex<Vec<String>>>,
    answer: Arc<Mutex<Answer>>,
    ask: Ask,
}

fn asker() -> Asker {
    let asked: Arc<Mutex<Vec<String>>> = Default::default();
    let answer = Arc::new(Mutex::new(Answer::Once));
    let (a2, ans2) = (asked.clone(), answer.clone());
    let ask: Ask = Arc::new(move |summary, _reason, _key| {
        a2.lock().unwrap().push(summary);
        let a = *ans2.lock().unwrap();
        Box::pin(async move { Some(Ok(a)) })
    });
    Asker { asked, answer, ask }
}

fn call(server: &str, tool: &str) -> Op {
    Op { server: server.into(), method: Method::Call { tool: tool.into(), args: Default::default(), timeout: None } }
}

fn text(r: &OpReply) -> String {
    match &r.value {
        Some(v) => v["content"][0]["text"].as_str().unwrap_or_default().to_string(),
        None => panic!("no value: {r:?}"),
    }
}

#[tokio::test]
async fn state_survives_between_calls_and_the_gate_runs_in_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, trust) = (dir.path().join("mcp.json"), dir.path().join("mcp-trust.json"));
    write_cfg(&cfg, "1");
    let notices: Arc<Mutex<Vec<String>>> = Default::default();
    let n2 = notices.clone();
    let pool = Pool::with_paths(cfg.clone(), trust, dir.path().join("logs"), Some(Arc::new(move |m| n2.lock().unwrap().push(m))));
    let a = asker();

    // 1. started once, keeps its state; every contact with the untrusted server is asked, with
    //    the summary built from the operation
    let r = pool.handle(call("cad", "counter"), &a.ask).await;
    assert_eq!(text(&r), "1");
    assert!(r.notes.iter().any(|n| n.contains("started MCP server 'cad'")), "{:?}", r.notes);
    assert_eq!(text(&pool.handle(call("cad", "counter"), &a.ask).await), "2");
    assert_eq!(a.asked.lock().unwrap().len(), 2);
    assert!(a.asked.lock().unwrap()[1].starts_with("qwenlake mcp call cad counter"), "{:?}", a.asked.lock().unwrap());
    assert!(notices.lock().unwrap().iter().any(|n| n.contains("started")));
    let pid: u32 = text(&pool.handle(call("cad", "pid"), &a.ask).await).parse().unwrap();
    assert_eq!(pool.running().await, vec!["cad".to_string()]);

    // 2. denied: nothing runs, the state is untouched
    *a.answer.lock().unwrap() = Answer::Deny;
    assert!(pool.handle(call("cad", "counter"), &a.ask).await.denied);
    *a.answer.lock().unwrap() = Answer::Once;
    assert_eq!(text(&pool.handle(call("cad", "counter"), &a.ask).await), "3");

    // 3. only session-held servers; unknown ones are errors
    let r = pool.handle(call("plain", "counter"), &a.ask).await;
    assert!(r.error.unwrap().contains("not held by the session"));
    assert!(pool.handle(call("nope", "counter"), &a.ask).await.error.unwrap().contains("no MCP server named"));

    // 4. stop: the process ends, the next call starts fresh (stop needs no approval)
    let n = a.asked.lock().unwrap().len();
    let r = pool.handle(Op { server: "cad".into(), method: Method::Stop }, &a.ask).await;
    assert!(r.notes[0].contains("stopped"), "{r:?}");
    assert_eq!(a.asked.lock().unwrap().len(), n);
    assert!(gone_soon(pid).await, "server {pid} survived stop");
    assert_eq!(text(&pool.handle(call("cad", "counter"), &a.ask).await), "1");

    // 5. a changed entry restarts the server, and says so
    write_cfg(&cfg, "2");
    let r = pool.handle(call("cad", "counter"), &a.ask).await;
    assert_eq!(text(&r), "1");
    assert!(r.notes.iter().any(|n| n.contains("changed the entry")), "{:?}", r.notes);

    // 6. a server that died between calls: an error that says the state is lost (no silent
    //    restart), then the next call starts it fresh
    let pid: u32 = text(&pool.handle(call("cad", "pid"), &a.ask).await).parse().unwrap();
    kill(pid);
    assert!(gone_soon(pid).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let e = pool.handle(call("cad", "counter"), &a.ask).await.error.unwrap_or_default();
    assert!(e.contains("exited") && e.contains("state is lost"), "{e}");
    assert_eq!(text(&pool.handle(call("cad", "counter"), &a.ask).await), "1");

    // 7. end of the session: the server and the processes it started are gone
    let pid: u32 = text(&pool.handle(call("cad", "pid"), &a.ask).await).parse().unwrap();
    let child: u32 = text(&pool.handle(call("cad", "spawn_child"), &a.ask).await).parse().unwrap();
    assert!(alive(child));
    pool.shutdown().await;
    assert!(gone_soon(pid).await, "server {pid} survived the session");
    assert!(gone_soon(child).await, "child {child} survived the session");
    assert!(pool.running().await.is_empty());
}

/// The `--timeout` of the call that starts a session server is that call's alone: later calls
/// without one get the default, not the first call's value.
#[tokio::test]
async fn the_starting_calls_timeout_does_not_stick() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, trust) = (dir.path().join("mcp.json"), dir.path().join("mcp-trust.json"));
    write_cfg(&cfg, "1");
    let pool = Pool::with_paths(cfg, trust, dir.path().join("logs"), None);
    let a = asker();
    let with = |tool: &str, args: serde_json::Value, timeout: Option<u64>| Op {
        server: "cad".into(),
        method: Method::Call { tool: tool.into(), args: args.as_object().unwrap().clone(), timeout },
    };

    // started by a call with a 1 s timeout
    assert_eq!(text(&pool.handle(with("counter", serde_json::json!({}), Some(1)), &a.ask).await), "1");
    // a 2 s call without --timeout runs under the default, not the 1 s
    let r = pool.handle(with("slow", serde_json::json!({"seconds": 2}), None), &a.ask).await;
    assert!(r.error.is_none(), "{r:?}");
    // an explicit --timeout still applies to its own call
    let r = pool.handle(with("slow", serde_json::json!({"seconds": 3}), Some(1)), &a.ask).await;
    assert!(r.error.as_deref().unwrap_or_default().contains("within 1 s"), "{r:?}");
    pool.shutdown().await;
}

fn kill(pid: u32) {
    if cfg!(windows) {
        let _ = std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output();
    } else {
        let _ = std::process::Command::new("kill").args(["-9", &pid.to_string()]).status();
    }
}

#[tokio::test]
async fn the_channel_runs_operations_only_with_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, trust) = (dir.path().join("mcp.json"), dir.path().join("mcp-trust.json"));
    write_cfg(&cfg, "1");
    let pool = Pool::with_paths(cfg, trust, dir.path().join("logs"), None);
    let a = asker();
    let (p2, ask) = (pool.clone(), a.ask.clone());
    let handler: approval::OpHandler = Arc::new(move |op| {
        let (pool, ask) = (p2.clone(), ask.clone());
        Box::pin(async move { pool.handle(op, &ask).await })
    });
    let ep = approval::listen_with_ops(|_r: approval::Request| async { Answer::Deny }, Some(handler)).unwrap();
    assert_eq!(text(&approval::op_at(&ep.addr, &ep.token, &call("cad", "counter")).await.unwrap()), "1");
    assert_eq!(text(&approval::op_at(&ep.addr, &ep.token, &call("cad", "counter")).await.unwrap()), "2");
    // A process without the token gets nothing done and the user is not even asked.
    let n = a.asked.lock().unwrap().len();
    assert!(approval::op_at(&ep.addr, "not-the-token", &call("cad", "counter")).await.is_err());
    assert_eq!(a.asked.lock().unwrap().len(), n);
    // A request with the token still goes through the user (the gate is session-side).
    *a.answer.lock().unwrap() = Answer::Deny;
    assert!(approval::op_at(&ep.addr, &ep.token, &call("cad", "counter")).await.unwrap().denied);
    *a.answer.lock().unwrap() = Answer::Once;
    assert_eq!(text(&approval::op_at(&ep.addr, &ep.token, &call("cad", "counter")).await.unwrap()), "3");
    // Status lists it.
    let st = approval::op_at(&ep.addr, &ep.token, &Op { server: String::new(), method: Method::Status }).await.unwrap();
    assert_eq!(st.value, Some(serde_json::json!(["cad"])));
    pool.shutdown().await;
}

/// qwenlake killed without cleaning up: the server must not outlive it. Windows: the job object
/// (kill on close) ends the server and its children. Linux: the kernel signals the server
/// (parent death); macOS: the server sees its stdin close. Children a Unix server starts are
/// its own business there.
#[tokio::test]
async fn a_killed_session_takes_its_servers_along() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, trust) = (dir.path().join("mcp.json"), dir.path().join("mcp-trust.json"));
    write_cfg(&cfg, "1");
    let mut holder = std::process::Command::new(fixture_exe())
        .args(["hold", &cfg.display().to_string(), &trust.display().to_string(), "cad"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::BufRead;
    let mut lines = std::io::BufReader::new(holder.stdout.take().unwrap()).lines();
    let mut pid_of = |what: &str| -> u32 {
        let l = lines.next().unwrap().unwrap();
        l.strip_prefix(&format!("{what} ")).unwrap_or_else(|| panic!("{l}")).trim().parse().unwrap_or_else(|_| panic!("{l}"))
    };
    let server = pid_of("SERVER");
    let child = pid_of("CHILD");
    assert!(alive(server) && alive(child));
    holder.kill().unwrap(); // TerminateProcess / SIGKILL: no cleanup runs
    let _ = holder.wait();
    assert!(gone_soon(server).await, "server {server} outlived the killed session");
    if cfg!(windows) {
        assert!(gone_soon(child).await, "child {child} outlived the killed session");
    } else {
        kill(child);
    }
}
