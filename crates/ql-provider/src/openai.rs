//! OpenAI-compatible chat completions client (QwenCloud `/compatible-mode/v1`).

use crate::sse::SseParser;
use crate::{ChatRequest, Provider, ProviderError, StreamEvent, Usage};
use futures::StreamExt;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;

pub const TOKEN_PLAN_BASE: &str = "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1";

#[derive(Clone)]
pub struct OpenAiProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
}

impl OpenAiProvider {
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Result<Self, ProviderError> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(300))
            .user_agent(concat!("qwenlake/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| ProviderError::Config(e.to_string()))?;
        Ok(Self { client, base_url: base_url.into().trim_end_matches('/').to_string(), api_key: api_key.into() })
    }

    async fn open(&self, body: &Value) -> Result<reqwest::Response, ProviderError> {
        let url = format!("{}/chat/completions", self.base_url);
        let mut attempt = 0u32;
        loop {
            let res = self
                .client
                .post(&url)
                .bearer_auth(&self.api_key)
                .json(body)
                .send()
                .await
                .map_err(|e| ProviderError::Network(e.to_string()));
            let err = match res {
                Ok(r) if r.status().is_success() => return Ok(r),
                Ok(r) => {
                    let status = r.status().as_u16();
                    let text = r.text().await.unwrap_or_default();
                    classify_error(status, &text)
                }
                Err(e) => e,
            };
            attempt += 1;
            if !err.is_retryable() || attempt >= 4 {
                return Err(err);
            }
            tokio::time::sleep(Duration::from_millis(1000 * 2u64.pow(attempt - 1))).await;
        }
    }
}

pub fn classify_error(status: u16, body: &str) -> ProviderError {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let code = v.pointer("/error/code").or_else(|| v.get("code")).and_then(|c| c.as_str()).unwrap_or("");
    let msg = v
        .pointer("/error/message")
        .or_else(|| v.get("message"))
        .and_then(|c| c.as_str())
        .unwrap_or(body)
        .to_string();
    match status {
        429 if code.contains("insufficient_quota") || msg.contains("insufficient_quota") => ProviderError::Quota(msg),
        429 => ProviderError::RateLimited(msg),
        _ => ProviderError::Http { status, body: if code.is_empty() { msg } else { format!("{code}: {msg}") } },
    }
}

/// Parse one SSE `data:` payload into stream events.
pub fn parse_chunk(data: &str) -> Result<Vec<StreamEvent>, ProviderError> {
    let v: Value = serde_json::from_str(data).map_err(|e| ProviderError::Protocol(format!("{e}: {data}")))?;
    if let Some(err) = v.get("error") {
        return Err(ProviderError::Protocol(err.to_string()));
    }
    let mut out = Vec::new();
    if let Some(choice) = v.pointer("/choices/0") {
        let delta = &choice["delta"];
        if let Some(r) = delta.get("reasoning_content").and_then(|x| x.as_str()) {
            if !r.is_empty() {
                out.push(StreamEvent::ReasoningDelta(r.to_string()));
            }
        }
        if let Some(t) = delta.get("content").and_then(|x| x.as_str()) {
            if !t.is_empty() {
                out.push(StreamEvent::TextDelta(t.to_string()));
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(|x| x.as_array()) {
            for (pos, c) in calls.iter().enumerate() {
                out.push(StreamEvent::ToolCallDelta {
                    index: c.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).unwrap_or(pos),
                    id: c.get("id").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(String::from),
                    name: c.pointer("/function/name").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(String::from),
                    arguments: c.pointer("/function/arguments").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                });
            }
        }
        if let Some(f) = choice.get("finish_reason").and_then(|x| x.as_str()) {
            out.push(StreamEvent::Finish(f.to_string()));
        }
    }
    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
        let n = |p: &str| u.pointer(p).and_then(|x| x.as_u64()).unwrap_or(0);
        out.push(StreamEvent::Usage(Usage {
            prompt_tokens: n("/prompt_tokens"),
            completion_tokens: n("/completion_tokens"),
            cached_tokens: n("/prompt_tokens_details/cached_tokens"),
            reasoning_tokens: n("/completion_tokens_details/reasoning_tokens"),
        }));
    }
    Ok(out)
}

impl Provider for OpenAiProvider {
    fn name(&self) -> &str {
        "qwencloud"
    }

    fn stream_chat(&self, req: ChatRequest) -> mpsc::Receiver<Result<StreamEvent, ProviderError>> {
        let (tx, rx) = mpsc::channel(256);
        let this = self.clone();
        tokio::spawn(async move {
            let body = req.to_wire();
            let resp = match this.open(&body).await {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    return;
                }
            };
            let mut stream = resp.bytes_stream();
            let mut parser = SseParser::default();
            loop {
                tokio::select! {
                    _ = tx.closed() => return, // receiver dropped: abort request
                    chunk = stream.next() => {
                        let Some(chunk) = chunk else { break };
                        let chunk = match chunk {
                            Ok(c) => c,
                            Err(e) => { let _ = tx.send(Err(ProviderError::Network(e.to_string()))).await; return; }
                        };
                        for data in parser.push(&chunk) {
                            if data.trim() == "[DONE]" { return; }
                            match parse_chunk(&data) {
                                Ok(evs) => for ev in evs { if tx.send(Ok(ev)).await.is_err() { return; } },
                                Err(e) => { let _ = tx.send(Err(e)).await; return; }
                            }
                        }
                    }
                }
            }
            if let Some(data) = parser.finish() {
                if data.trim() != "[DONE]" {
                    if let Ok(evs) = parse_chunk(&data) {
                        for ev in evs {
                            let _ = tx.send(Ok(ev)).await;
                        }
                    }
                }
            }
        });
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reasoning_text_tools_usage() {
        let ev = parse_chunk(r#"{"choices":[{"delta":{"reasoning_content":"hmm"},"index":0}]}"#).unwrap();
        assert_eq!(ev, vec![StreamEvent::ReasoningDelta("hmm".into())]);
        let ev = parse_chunk(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"shell","arguments":"{\"cmd\""}}]},"index":0}]}"#,
        )
        .unwrap();
        assert_eq!(
            ev,
            vec![StreamEvent::ToolCallDelta { index: 0, id: Some("call_1".into()), name: Some("shell".into()), arguments: "{\"cmd\"".into() }]
        );
        let ev = parse_chunk(
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":4}}}"#,
        )
        .unwrap();
        assert_eq!(ev, vec![StreamEvent::Usage(Usage { prompt_tokens: 10, completion_tokens: 5, cached_tokens: 4, reasoning_tokens: 0 })]);
    }

    #[test]
    fn classifies_429s() {
        assert!(matches!(classify_error(429, r#"{"error":{"code":"insufficient_quota","message":"x"}}"#), ProviderError::Quota(_)));
        assert!(matches!(classify_error(429, r#"{"error":{"message":"Requests rate limit exceeded"}}"#), ProviderError::RateLimited(_)));
    }
}
