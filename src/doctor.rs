//! `qwenlake doctor [--probe]`: connectivity check and per-model capability probes.

use futures::StreamExt;
use ql_provider::models::{self, Thinking};
use ql_provider::{ChatRequest, Message, Provider, ProviderError, Role, StreamEvent, ToolCall, ToolDef, Usage};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default, Debug)]
struct Collected {
    text: String,
    reasoning: String,
    calls: BTreeMap<usize, (Option<String>, String, String)>,
    usage: Option<Usage>,
    ttft: Option<Duration>,
    total: Duration,
}

async fn collect(p: &dyn Provider, req: ChatRequest) -> Result<Collected, ProviderError> {
    let t0 = Instant::now();
    let mut rx = p.stream_chat(req);
    let mut c = Collected::default();
    while let Some(ev) = rx.recv().await {
        match ev? {
            StreamEvent::TextDelta(d) => {
                c.ttft.get_or_insert(t0.elapsed());
                c.text.push_str(&d)
            }
            StreamEvent::ReasoningDelta(d) => {
                c.ttft.get_or_insert(t0.elapsed());
                c.reasoning.push_str(&d)
            }
            StreamEvent::ToolCallDelta { index, id, name, arguments } => {
                c.ttft.get_or_insert(t0.elapsed());
                let s = c.calls.entry(index).or_default();
                if id.is_some() {
                    s.0 = id;
                }
                if let Some(n) = name {
                    s.1.push_str(&n);
                }
                s.2.push_str(&arguments);
            }
            StreamEvent::Usage(u) => c.usage = Some(u),
            StreamEvent::Finish(_) => {}
        }
    }
    c.total = t0.elapsed();
    Ok(c)
}

pub async fn quick(p: &dyn Provider, model: &str) -> anyhow::Result<()> {
    let req = ChatRequest {
        model: model.into(),
        messages: vec![Message::user("Reply with exactly: OK")],
        tools: vec![],
        extra: Default::default(),
        replay_reasoning: false,
    };
    let c = collect(p, req).await?;
    println!("usage:    {:?}", c.usage.unwrap_or_default());
    println!("reply:    {:?} (reasoning chars: {})", c.text.trim(), c.reasoning.len());
    println!("latency:  first token {:?}, total {:?}", c.ttft.unwrap_or_default(), c.total);
    println!("OK");
    Ok(())
}

#[derive(Serialize, Default, Debug)]
pub struct ProbeResult {
    pub model: String,
    pub basic: Option<String>,
    pub reasoning_chars: usize,
    pub ttft_ms: u128,
    pub tool_call: Option<String>,
    pub tool_roundtrip: Option<String>,
    pub effort: Option<String>,
    pub cached_tokens_seen: u64,
    pub errors: Vec<String>,
}

fn tool_def() -> ToolDef {
    ToolDef {
        name: "get_weather".into(),
        description: "Get the current weather for a city.".into(),
        parameters: json!({"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}),
    }
}

pub async fn probe_one(p: Arc<dyn Provider>, model: String) -> ProbeResult {
    let reg = models::registry();
    let info = reg.lookup(&model).cloned().unwrap_or_default();
    let mut r = ProbeResult { model: model.clone(), ..Default::default() };
    let thinking = if info.thinking == Thinking::None { Default::default() } else { info.thinking_params.clone() };

    // 1. Basic streaming with thinking params from the registry.
    let req = ChatRequest {
        model: model.clone(),
        messages: vec![Message::user("What is 17*23? Answer with just the number.")],
        tools: vec![],
        extra: thinking.clone(),
        replay_reasoning: info.replay_reasoning,
    };
    match collect(&*p, req).await {
        Ok(c) => {
            r.basic = Some(if c.text.contains("391") { "ok".into() } else { format!("unexpected: {:.40}", c.text.trim()) });
            r.reasoning_chars = c.reasoning.len();
            r.ttft_ms = c.ttft.unwrap_or_default().as_millis();
        }
        Err(e) => r.errors.push(format!("basic: {e}")),
    }

    // 2. Tool call + result round-trip (two requests).
    let sys = Message::system("You are a test harness. Use tools when asked.");
    let user = Message::user("What's the weather in Helsinki? Use the get_weather tool.");
    let req = ChatRequest {
        model: model.clone(),
        messages: vec![sys.clone(), user.clone()],
        tools: vec![tool_def()],
        extra: thinking.clone(),
        replay_reasoning: info.replay_reasoning,
    };
    match collect(&*p, req).await {
        Ok(c) => match c.calls.get(&0) {
            Some((id, name, args)) => {
                let valid = serde_json::from_str::<serde_json::Value>(args).is_ok();
                r.tool_call = Some(format!("{name}{} {}", if id.is_some() { "" } else { " (no id!)" }, if valid { "json ok" } else { "BAD JSON" }));
                let call = ToolCall { id: id.clone().unwrap_or_else(|| "call_0".into()), name: name.clone(), arguments: args.clone() };
                let assistant = Message {
                    role: Role::Assistant,
                    content: c.text.clone(),
                    reasoning: (!c.reasoning.is_empty()).then(|| c.reasoning.clone()),
                    tool_calls: vec![call.clone()],
                    tool_call_id: None,
                    images: vec![],
                };
                let req = ChatRequest {
                    model: model.clone(),
                    messages: vec![sys, user, assistant, Message::tool_result(call.id, r#"{"temp_c": -7, "sky": "snow"}"#)],
                    tools: vec![tool_def()],
                    extra: thinking.clone(),
                    replay_reasoning: info.replay_reasoning,
                };
                match collect(&*p, req).await {
                    Ok(c2) => {
                        r.tool_roundtrip = Some(if c2.text.contains('7') { "ok".into() } else { format!("unexpected: {:.40}", c2.text.trim()) });
                        r.cached_tokens_seen = c2.usage.map(|u| u.cached_tokens).unwrap_or(0);
                    }
                    Err(e) => r.errors.push(format!("roundtrip: {e}")),
                }
            }
            None => r.tool_call = Some(format!("no call; text: {:.40}", c.text.trim())),
        },
        Err(e) => r.errors.push(format!("tool: {e}")),
    }

    // 3. Reasoning effort acceptance (lowest listed value).
    if let Some(e) = info.efforts.first() {
        let mut extra = thinking.clone();
        extra.insert("reasoning_effort".into(), json!(e));
        let req = ChatRequest { model: model.clone(), messages: vec![Message::user("Say hi.")], tools: vec![], extra, replay_reasoning: false };
        r.effort = Some(match collect(&*p, req).await {
            Ok(_) => format!("{e}: ok"),
            Err(err) => format!("{e}: {err}"),
        });
    }
    r
}

pub async fn probe(p: Arc<dyn Provider>, only: Option<Vec<String>>, concurrency: usize) -> anyhow::Result<()> {
    let ids: Vec<String> = match only {
        Some(v) => v,
        None => models::registry().models.iter().map(|m| m.id.clone()).collect(),
    };
    eprintln!("probing {} models (≈4 small requests each, {} at a time)…", ids.len(), concurrency);
    let results: Vec<ProbeResult> = futures::stream::iter(ids.into_iter().map(|m| {
        let p = p.clone();
        async move {
            let r = probe_one(p, m).await;
            eprintln!("  done: {}", r.model);
            r
        }
    }))
    .buffer_unordered(concurrency.max(1))
    .collect()
    .await;

    let mut results = results;
    results.sort_by(|a, b| a.model.cmp(&b.model));
    println!("{:<26} {:<6} {:>6} {:>7} {:<22} {:<9} {:<12} {}", "model", "basic", "think", "ttft", "tool call", "roundtrip", "effort", "errors");
    for r in &results {
        println!(
            "{:<26} {:<6} {:>6} {:>6}ms {:<22} {:<9} {:<12} {}",
            r.model,
            r.basic.as_deref().map(short).unwrap_or("-"),
            r.reasoning_chars,
            r.ttft_ms,
            r.tool_call.as_deref().unwrap_or("-"),
            r.tool_roundtrip.as_deref().map(short).unwrap_or("-"),
            r.effort.as_deref().unwrap_or("-"),
            r.errors.join(" | ")
        );
    }
    if let Some(dir) = dirs::data_local_dir().map(|d| d.join("qwenlake")) {
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("probe-{}.json", chrono::Utc::now().format("%Y%m%d-%H%M%S")));
        if std::fs::write(&path, serde_json::to_string_pretty(&results)?).is_ok() {
            println!("\nsaved: {}", path.display());
        }
    }
    Ok(())
}

fn short(s: &str) -> &str {
    if s.len() > 9 { &s[..s.char_indices().nth(9).map(|(i, _)| i).unwrap_or(s.len())] } else { s }
}
