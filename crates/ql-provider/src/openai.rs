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
            let opened = tokio::select! {
                _ = tx.closed() => return, // receiver dropped: abort, also while waiting to retry
                r = this.open(&body) => r,
            };
            let resp = match opened {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    return;
                }
            };
            let mut stream = resp.bytes_stream();
            let mut parser = SseParser::default();
            let mut finished = false;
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
                            if !forward(&data, &tx, &mut finished).await { return; }
                        }
                    }
                }
            }
            // A last line without its end: complete, or cut off (then it isn't JSON).
            if let Some(data) = parser.finish().filter(|d| d.trim() == "[DONE]" || serde_json::from_str::<Value>(d).is_ok()) {
                if !forward(&data, &tx, &mut finished).await { return; }
            }
            // The body ended cleanly, but the model's answer did not (a proxy or server gave up).
            if !finished {
                let _ = tx.send(Err(ProviderError::incomplete())).await;
            }
        });
        rx
    }
}

/// Send the events of one SSE payload on. False when the stream is over (end marker, error, or
/// nobody listens any more).
async fn forward(data: &str, tx: &mpsc::Sender<Result<StreamEvent, ProviderError>>, finished: &mut bool) -> bool {
    if data.trim() == "[DONE]" {
        // The end marker also completes a response from a server that sends no finish_reason.
        if !*finished {
            let _ = tx.send(Ok(StreamEvent::Finish("stop".into()))).await;
        }
        return false;
    }
    match parse_chunk(data) {
        Ok(evs) => {
            for ev in evs {
                *finished |= matches!(ev, StreamEvent::Finish(_));
                if tx.send(Ok(ev)).await.is_err() {
                    return false;
                }
            }
            true
        }
        Err(e) => {
            let _ = tx.send(Err(e)).await;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

    /// A server on a local port that reads one request, answers with `response`, and closes.
    async fn serve(response: String) -> OpenAiProvider {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            read_request(&mut s).await;
            s.write_all(response.as_bytes()).await.unwrap();
        });
        OpenAiProvider::new(url, "k").unwrap()
    }

    async fn read_request(s: &mut tokio::net::TcpStream) {
        let mut got = vec![];
        loop {
            got.push(s.read_u8().await.unwrap());
            if let Some(h) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&got[..h]).to_lowercase();
                let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap().trim().parse().unwrap();
                if got.len() == h + 4 + len {
                    return;
                }
            }
        }
    }

    fn req() -> ChatRequest {
        ChatRequest { model: "m".into(), messages: vec![crate::Message::user("x")], tools: vec![], extra: Default::default(), replay_reasoning: false }
    }

    /// The events for a complete HTTP response with this event stream as its body.
    async fn events(sse: &str) -> Vec<Result<StreamEvent, ProviderError>> {
        let p = serve(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}", sse.len())).await;
        let (mut rx, mut evs) = (p.stream_chat(req()), vec![]);
        while let Some(e) = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("stream hangs") {
            evs.push(e);
        }
        evs
    }

    #[tokio::test]
    async fn a_response_is_complete_only_with_an_end_signal() {
        const TEXT: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n";
        const FINISH: &str = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}";
        let finishes = |evs: &[Result<StreamEvent, ProviderError>]| evs.iter().filter(|e| matches!(e, Ok(StreamEvent::Finish(_)))).count();
        // Finish reason with and without [DONE], also in a last line without its line end; [DONE] only.
        for end in [format!("{FINISH}\n\ndata: [DONE]\n\n"), format!("{FINISH}\n\n"), FINISH.to_string(), "data: [DONE]\n\n".into(), "data: [DONE]".into()] {
            let evs = events(&format!("{TEXT}{end}")).await;
            assert!(evs.iter().all(|e| e.is_ok()) && finishes(&evs) == 1, "{end:?}: {evs:?}");
        }
        // Neither; and a last line that was cut off.
        let evs = events(TEXT).await;
        assert!(matches!(evs.last(), Some(Err(e)) if e.is_retryable()) && finishes(&evs) == 0, "{evs:?}");
        let evs = events(&format!("{TEXT}data: {{\"choices\":[{{\"del")).await;
        assert!(matches!(evs.last(), Some(Err(e)) if e.is_retryable()) && finishes(&evs) == 0, "{evs:?}");
        // Cut off after the finish signal (in the usage line): the answer is complete.
        let evs = events(&format!("{TEXT}{FINISH}\n\ndata: {{\"usa")).await;
        assert!(evs.iter().all(|e| e.is_ok()) && finishes(&evs) == 1, "{evs:?}");
    }

    #[tokio::test]
    async fn dropping_the_receiver_closes_a_request_that_has_no_answer_yet() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rx = OpenAiProvider::new(format!("http://{}", l.local_addr().unwrap()), "k").unwrap().stream_chat(req());
        let (mut s, _) = l.accept().await.unwrap();
        read_request(&mut s).await;
        drop(rx);
        let closed = tokio::time::timeout(Duration::from_secs(5), s.read(&mut [0; 1])).await.expect("the request goes on");
        assert!(matches!(closed, Ok(0) | Err(_)));
    }

    #[tokio::test]
    async fn dropping_the_receiver_stops_retries() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rx = OpenAiProvider::new(format!("http://{}", l.local_addr().unwrap()), "k").unwrap().stream_chat(req());
        let (mut s, _) = l.accept().await.unwrap();
        read_request(&mut s).await;
        s.write_all(b"HTTP/1.1 500 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await; // it now waits 1 s before the retry
        drop(rx);
        assert!(tokio::time::timeout(Duration::from_secs(2), l.accept()).await.is_err(), "a cancelled request was sent again");
    }

    #[test]
    fn classifies_429s() {
        assert!(matches!(classify_error(429, r#"{"error":{"code":"insufficient_quota","message":"x"}}"#), ProviderError::Quota(_)));
        assert!(matches!(classify_error(429, r#"{"error":{"message":"Requests rate limit exceeded"}}"#), ProviderError::RateLimited(_)));
    }
}
