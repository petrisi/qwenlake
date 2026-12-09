//! Before/after measurement for harness fixes 1-4 (plan 2): run one task headless on a live
//! model and keep the session log. Opt-in, needs QWENLAKE_API_KEY:
//!   1. copy tests/measure/charts (render with `python3 render.py all` inside it; needs Pillow)
//!      or the files of tests/measure/proj into an empty work dir;
//!   2. QL_MEASURE_TASK=image|code QL_MEASURE_DIR=<work dir> QL_MEASURE_SESSIONS=<dir> \
//!      cargo test -p ql-core --test measure -- --ignored --nocapture
//!   3. python -I tests/reasoning-phrases.py <sessions dir>

use ql_core::{AgentState, Command, CoreConfig, Event, tools::ShellKind};
use ql_provider::openai::{OpenAiProvider, TOKEN_PLAN_BASE};
use std::sync::Arc;
use std::time::Duration;

const IMAGE_TASK: &str = "In this folder, charts/01.png … charts/12.png are rendered by charts/render.py from charts/specs.json. \
Every chart must have flat bars (solid bars from the axis up) on a light background. Look at the images, four at a time, \
and find every chart that breaks this rule. Fix those charts in specs.json, re-render only them with \
`python3 render.py NN …` (run it inside charts/), then look at the re-rendered images and confirm they are now right. \
Do not judge from specs.json alone: the images are what counts. Report which charts were wrong and what you changed.";

const CODE_TASK: &str = "In this folder, inventory.py has unfinished functions; test_inventory.py describes what they must do. \
Implement them so that `python3 -m unittest -v` passes. Work in small steps: implement, run the tests, fix, repeat. \
Do not change the tests or stock.csv. Report when all tests pass.";

#[tokio::test]
#[ignore]
async fn measure_task() {
    let key = std::env::var("QWENLAKE_API_KEY").expect("QWENLAKE_API_KEY");
    let model = std::env::var("QL_LIVE_MODEL").unwrap_or_else(|_| "qwen4-max".into());
    let task = std::env::var("QL_MEASURE_TASK").expect("QL_MEASURE_TASK=image|code");
    let dir = std::path::PathBuf::from(std::env::var("QL_MEASURE_DIR").expect("QL_MEASURE_DIR"));
    let sessions = std::path::PathBuf::from(std::env::var("QL_MEASURE_SESSIONS").expect("QL_MEASURE_SESSIONS"));
    let p = Arc::new(OpenAiProvider::new(TOKEN_PLAN_BASE, key).unwrap());
    let cfg = CoreConfig {
        model: model.clone(),
        shell: ShellKind::platform_default(),
        cwd: dir.clone(),
        sessions_dir: Some(sessions),
        resume: None,
        effort: None,
        compact_at: 160_000,
        keep_recent_tokens: 20_000,
        cache_ttl_secs: 300,
        parallel_tools: true,
        tool_concurrency: 3,
        skills: None,
        skill_hint_min_score: None,
        memory: None,
        embeddings: None,
        subagent: None,
        max_steps: Some(80),
        role_prompt: None,
        shared_embedder: None,
        mcp_pool: None,
        safety: None,
        approvals: None,
        metadata: Default::default(),
    };
    let mut h = ql_core::spawn(p, cfg);
    let prompt = if task == "image" { IMAGE_TASK } else { CODE_TASK };
    h.commands.send(Command::Submit(prompt.into())).unwrap();
    let t = std::time::Instant::now();
    let (mut tools, mut done) = (0usize, false);
    let mut text = String::new();
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(600), h.events.recv()).await {
        match ev {
            Event::ToolStarted { .. } => tools += 1,
            Event::TextDelta(d) => text.push_str(&d),
            Event::AssistantDone { .. } => done = true,
            Event::State(AgentState::Idle) if done && tools > 0 => break,
            Event::Error(e) => eprintln!("error: {e}"),
            _ => {}
        }
    }
    h.commands.send(Command::Shutdown).unwrap();
    let _ = h.task.await;
    eprintln!("MEASURE task={task} model={model} tools={tools} secs={:.0}\nREPLY: {}", t.elapsed().as_secs_f64(), text.chars().rev().take(600).collect::<String>().chars().rev().collect::<String>());
}
