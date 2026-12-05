//! Live tests against QwenCloud. Opt-in: `cargo test -p ql-core --test live -- --ignored`
//! Needs QWENLAKE_API_KEY; model via QL_LIVE_MODEL (default qwen3.8-flash).

use ql_core::{AgentState, Command, CoreConfig, Event, tools::ShellKind};
use ql_provider::openai::{OpenAiProvider, TOKEN_PLAN_BASE};
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
#[ignore]
async fn live_edit_and_read_roundtrip() {
    let key = std::env::var("QWENLAKE_API_KEY").expect("QWENLAKE_API_KEY");
    let model = std::env::var("QL_LIVE_MODEL").unwrap_or_else(|_| "qwen3.8-flash".into());
    let dir = std::env::temp_dir().join(format!("ql-live-{}", ql_core::log::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("greeting.txt");
    std::fs::write(&file, "line one\nhello world\nline three\n").unwrap();

    let p = Arc::new(OpenAiProvider::new(TOKEN_PLAN_BASE, key).unwrap());
    let cfg = CoreConfig {
        model: model.clone(),
        shell: ShellKind::platform_default(),
        cwd: dir.clone(),
        sessions_dir: None,
        resume: None,
        effort: None,
        metadata: Default::default(),
    };
    let mut h = ql_core::spawn(p, cfg);
    h.commands
        .send(Command::Submit(format!(
            "In the file {} change the word `world` to `qwenlake` using the edit tool. Then use the read tool to verify, \
             and reply with the final second line only.",
            file.display()
        )))
        .unwrap();

    let mut saw_diff = false;
    let mut tools = vec![];
    let mut text = String::new();
    let mut idle = 0;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(120), h.events.recv()).await {
        match ev {
            Event::ToolStarted { name, .. } => tools.push(name),
            Event::ToolFinished { diff: Some(_), is_error: false, .. } => saw_diff = true,
            Event::TextDelta(d) => text.push_str(&d),
            Event::Error(e) => panic!("error: {e}"),
            Event::State(AgentState::Idle) => {
                idle += 1;
                if idle == 2 {
                    break;
                }
            }
            _ => {}
        }
    }
    eprintln!("model={model} tools={tools:?} reply={text:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "line one\nhello qwenlake\nline three\n");
    assert!(saw_diff, "edit should produce a diff");
    assert!(text.contains("hello qwenlake"));
}
