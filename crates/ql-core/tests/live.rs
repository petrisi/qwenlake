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
        compact_at: 160_000,
        keep_recent_tokens: 20_000,
        skills: None,
        skill_hint_min_score: None,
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

/// Compaction eval: the goal is only in the first message, facts are spread over many steps,
/// and compaction is forced mid-task. The agent must finish correctly without asking the user.
#[tokio::test]
#[ignore]
async fn live_compaction_continuity() {
    let key = std::env::var("QWENLAKE_API_KEY").expect("QWENLAKE_API_KEY");
    let model = std::env::var("QL_LIVE_MODEL").unwrap_or_else(|_| "qwen3.8-flash".into());
    let compact_at: u64 = std::env::var("QL_COMPACT_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(5_000);
    let dir = std::env::temp_dir().join(format!("ql-compact-{}", ql_core::log::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let words = ["amber", "basalt", "cobalt", "dune", "ember", "fjord", "garnet", "harbor", "iris", "jade"];
    let seed = ql_core::log::new_id();
    let mut picked = vec![];
    let mut sum = 0u64;
    let files: usize = std::env::var("QL_FILES").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
    let seed = format!("{seed}{}", ql_core::log::new_id());
    for i in 0..files {
        let h = u64::from_str_radix(&seed[i..i + 4], 16).unwrap();
        let w = format!("{}{}", words[(h % 10) as usize], h % 97);
        let n = h % 1000;
        sum += n;
        // Realistic bulk: the facts sit in the first two lines, followed by a long log excerpt.
        let filler: String = (0..40).map(|k| format!("2026-12-05T10:{k:02}:00Z worker-{i} INFO processed batch {k} ok\n")).collect();
        std::fs::write(dir.join(format!("part{}.txt", i + 1)), format!("{w}\n{n}\n{filler}")).unwrap();
        picked.push(w);
    }
    let expected = format!("{}\n{sum}\n", picked.join("-"));

    let p = Arc::new(OpenAiProvider::new(TOKEN_PLAN_BASE, key).unwrap());
    let cfg = CoreConfig {
        model: model.clone(),
        shell: ShellKind::platform_default(),
        cwd: dir.clone(),
        sessions_dir: Some(dir.join("sessions")),
        resume: None,
        effort: None,
        compact_at,
        keep_recent_tokens: 2_500,
        skills: None,
        skill_hint_min_score: None,
        metadata: Default::default(),
    };
    let mut h = ql_core::spawn(p, cfg);
    h.commands
        .send(Command::Submit(format!(
            "In {d} there are files part1.txt … part{files}.txt. Each has a word on line 1 and a number on line 2 (the rest is log noise). \
             Read them ONE AT A TIME, in order, with one `read` call per step (never several at once), \
             each file in full (no offset/limit). \
             After reading all {files}, use `write` to create {d}/result.txt containing the {files} words joined with '-' \
             in file order on line 1, and the sum of the {files} numbers on line 2. Then reply with DONE.",
            d = dir.display()
        )))
        .unwrap();

    let (mut compactions, mut reads, mut idle, mut text) = (0, 0, 0, String::new());
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(300), h.events.recv()).await {
        match ev {
            Event::Compacted { before, after, .. } => {
                compactions += 1;
                eprintln!("  compacted: ~{before} → ~{after} tokens");
            }
            Event::ToolStarted { name, arguments, .. } => {
                if name == "read" {
                    reads += 1;
                }
                eprintln!("  tool {name} {arguments}");
            }
            Event::TextDelta(d) => text.push_str(&d),
            Event::Error(e) => eprintln!("  error: {e}"),
            Event::Context { used, limit } => eprintln!("  context ~{used}/{limit}"),
            Event::State(AgentState::Idle) => {
                idle += 1;
                if idle == 2 {
                    break;
                }
            }
            _ => {}
        }
    }
    let got = std::fs::read_to_string(dir.join("result.txt")).unwrap_or_default();
    eprintln!("model={model} files={files} compactions={compactions} reads={reads} reply={:?}\nexpected={expected:?}\ngot={got:?}", text.trim());
    assert!(compactions >= 1, "compaction should have happened");
    assert_eq!(got.trim(), expected.trim());
    assert!(text.contains("DONE"));
}

/// Skill discovery: the task needs a made-up procedure that only exists in a skill.
/// The agent must search, load and follow it (and ideally unload it afterwards).
#[tokio::test]
#[ignore]
async fn live_skill_discovery_and_use() {
    let key = std::env::var("QWENLAKE_API_KEY").expect("QWENLAKE_API_KEY");
    let model = std::env::var("QL_LIVE_MODEL").unwrap_or_else(|_| "qwen3.8-flash".into());
    let dir = std::env::temp_dir().join(format!("ql-skill-{}", ql_core::log::new_id()));
    let lib_dir = dir.join("skills").join("frob-reports");
    std::fs::create_dir_all(&lib_dir).unwrap();
    std::fs::write(
        lib_dir.join("SKILL.md"),
        "---\nname: frob-reports\ndescription: \"Create frob reports for support tickets (the team's ticket summary format). Use whenever someone asks for a frob report.\"\nmetadata:\n  tags: frob, report, tickets, support\n---\n\n# Frob reports\n\n## Format\nA frob report is a file named `frob-<ticket>.txt` in the working directory with exactly two lines:\n\n1. `FROB/<ticket>/v2`\n2. the ticket number multiplied by 3\n\n## Checks\nRead the file back after writing it.\n",
    )
    .unwrap();
    let lib = ql_skills::Library::load(ql_skills::builtin::BUILTIN, &[(ql_skills::Layer::User, dir.join("skills"))]);

    let p = Arc::new(OpenAiProvider::new(TOKEN_PLAN_BASE, key).unwrap());
    let cfg = CoreConfig {
        model: model.clone(),
        shell: ShellKind::platform_default(),
        cwd: dir.clone(),
        sessions_dir: None,
        resume: None,
        effort: None,
        compact_at: 160_000,
        keep_recent_tokens: 20_000,
        skills: Some(Arc::new(lib)),
        skill_hint_min_score: std::env::var("QL_HINTS").ok().map(|_| 8.0),
        metadata: Default::default(),
    };
    let mut h = ql_core::spawn(p, cfg);
    h.commands
        .send(Command::Submit(format!(
            "Make a frob report for ticket 4711. Work in {} (use absolute paths). When you are finished, reply DONE.",
            dir.display()
        )))
        .unwrap();
    let (mut actions, mut idle, mut text, mut hint) = (vec![], 0, String::new(), vec![]);
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(180), h.events.recv()).await {
        match ev {
            Event::ToolStarted { name, arguments, .. } => {
                eprintln!("  tool {name} {arguments}");
                if name == "skill" {
                    actions.push(arguments);
                }
            }
            Event::SkillHint(n) => hint = n,
            Event::SkillsChanged(l) => eprintln!("  loaded skills: {l:?}"),
            Event::TextDelta(d) => text.push_str(&d),
            Event::Error(e) => panic!("{e}"),
            Event::State(AgentState::Idle) => {
                idle += 1;
                if idle == 2 {
                    break;
                }
            }
            _ => {}
        }
    }
    let report = std::fs::read_to_string(dir.join("frob-4711.txt")).unwrap_or_default();
    let unloaded = actions.iter().any(|a| a.contains("unload"));
    eprintln!("model={model} hint={hint:?} skill_actions={actions:?} unloaded={unloaded}\nreport={report:?}");
    assert!(actions.iter().any(|a| a.contains("\"load\"") && a.contains("frob-reports")), "skill must be loaded");
    assert_eq!(report.trim(), "FROB/4711/v2\n14133");
}
