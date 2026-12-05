//! Realtime voice session with `qwen-audio-3.0-realtime-plus` over WebSocket.
//! Audio in: 16 kHz mono PCM16 chunks; audio out: 24 kHz mono PCM16. The model acts as a voice
//! front end: it talks with the user and calls the `delegate` tool to hand work to the agent.

use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

pub type Result<T> = std::result::Result<T, String>;

pub const DEFAULT_INSTRUCTIONS: &str = "You are the voice of qwenlake, a coding and system-maintenance agent running on the \
user's computer. Speak briefly and naturally (one to three sentences). You cannot run commands or read files yourself: \
for anything that needs action on the computer (files, commands, code, research, checking status), call the `delegate` \
tool with a complete, self-contained task description in English, then tell the user you are on it. When a message \
starting with [agent result] arrives, summarize the result for the user in a few spoken sentences: lead with the \
outcome, skip code and long paths unless asked.";

#[derive(Debug, Clone)]
pub struct VoiceConfig {
    /// `wss://…/api-ws/v1/realtime?model=…`
    pub url: String,
    pub key: String,
    pub voice: String,
    pub instructions: String,
    /// `server_vad`, `smart_turn_v2`, or `manual` (push-to-talk).
    pub turn_detection: String,
    pub language: Option<String>,
}

impl VoiceConfig {
    /// From the OpenAI-compatible base URL (`https://host/compatible-mode/v1`).
    pub fn from_base(base: &str, key: &str, model: &str) -> Self {
        let host = base.trim_end_matches('/').trim_end_matches("/compatible-mode/v1").replacen("https://", "wss://", 1).replacen("http://", "ws://", 1);
        Self {
            url: format!("{host}/api-ws/v1/realtime?model={model}"),
            key: key.into(),
            voice: "longanqian".into(),
            instructions: DEFAULT_INSTRUCTIONS.into(),
            turn_detection: "server_vad".into(),
            language: Some("en".into()),
        }
    }
}

#[derive(Debug, Clone)]
pub enum VoiceEvent {
    Ready,
    /// The user started speaking (stop playback: barge-in).
    SpeechStarted,
    UserTranscript(String),
    AssistantTranscript(String),
    /// 24 kHz mono PCM16.
    Audio(Vec<i16>),
    FunctionCall { call_id: String, name: String, arguments: String },
    ResponseDone,
    Error(String),
    Closed,
}

#[derive(Debug, Clone)]
pub enum VoiceCommand {
    /// 16 kHz mono PCM16 microphone audio.
    Audio(Vec<i16>),
    /// Result of a tool call; a response follows automatically.
    FunctionOutput { call_id: String, output: String },
    /// Inject text (e.g. an agent result) and ask the model to respond.
    Say(String),
    Cancel,
    Close,
}

pub fn delegate_tool() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "delegate",
            "description": "Hand a task to the qwenlake agent, which can run commands, read and edit files, search the web and its memory. Use for anything that needs action on the computer.",
            "parameters": {
                "type": "object",
                "properties": {"task": {"type": "string", "description": "Complete, self-contained instructions for the agent"}},
                "required": ["task"]
            }
        }
    })
}

fn b64(pcm: &[i16]) -> String {
    let mut bytes = Vec::with_capacity(pcm.len() * 2);
    for s in pcm {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Connect, configure the session and run it in the background.
pub async fn connect(cfg: VoiceConfig) -> Result<(mpsc::UnboundedSender<VoiceCommand>, mpsc::UnboundedReceiver<VoiceEvent>)> {
    let mut req = cfg.url.as_str().into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut().insert("Authorization", format!("Bearer {}", cfg.key).parse().map_err(|_| "bad key".to_string())?);
    let (ws, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| format!("realtime connect: {e}"))?;
    let (mut sink, mut stream) = ws.split();
    let turn = match cfg.turn_detection.as_str() {
        "manual" => Value::Null,
        "smart_turn_v2" => json!({"type": "smart_turn_v2"}),
        _ => json!({"type": "server_vad", "threshold": 0.5, "silence_duration_ms": 700}),
    };
    let mut session = json!({
        "modalities": ["audio", "text"],
        "voice": cfg.voice,
        "instructions": cfg.instructions,
        "input_audio_format": "pcm",
        "output_audio_format": "pcm",
        "turn_detection": turn,
        "tools": [delegate_tool()],
    });
    if let Some(l) = &cfg.language {
        session["input_audio_transcription"] = json!({ "language": l });
    }
    let update = json!({"type": "session.update", "session": session});
    sink.send(Message::Text(update.to_string().into())).await.map_err(|e| e.to_string())?;

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<VoiceCommand>();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<VoiceEvent>();
    tokio::spawn(async move {
        let mut ready = false;
        let mut responding = false;
        // response.create must wait until the current response is done.
        let mut pending_create = false;
        let mut transcript = String::new();
        loop {
            tokio::select! {
                msg = stream.next() => {
                    let Some(Ok(msg)) = msg else { let _ = ev_tx.send(VoiceEvent::Closed); break };
                    let text = match msg {
                        Message::Text(t) => t.to_string(),
                        Message::Close(f) => {
                            let _ = ev_tx.send(VoiceEvent::Error(format!("connection closed{}", f.map(|f| format!(": {} {}", f.code, f.reason)).unwrap_or_default())));
                            let _ = ev_tx.send(VoiceEvent::Closed);
                            break;
                        }
                        _ => continue,
                    };
                    let v: Value = serde_json::from_str(&text).unwrap_or_default();
                    let ev = match v["type"].as_str().unwrap_or("") {
                        "session.updated" if !ready => { ready = true; Some(VoiceEvent::Ready) }
                        "input_audio_buffer.speech_started" => Some(VoiceEvent::SpeechStarted),
                        "conversation.item.input_audio_transcription.completed" => v["transcript"].as_str().map(|t| VoiceEvent::UserTranscript(t.trim().to_string())),
                        "response.created" => { responding = true; transcript.clear(); None }
                        "response.audio.delta" => v["delta"].as_str().and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
                            .map(|b| VoiceEvent::Audio(b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())),
                        "response.audio_transcript.delta" => { transcript.push_str(v["delta"].as_str().unwrap_or("")); None }
                        "response.audio_transcript.done" => {
                            let t = v["transcript"].as_str().map(String::from).unwrap_or_else(|| std::mem::take(&mut transcript));
                            (!t.trim().is_empty()).then(|| VoiceEvent::AssistantTranscript(t.trim().to_string()))
                        }
                        "response.function_call_arguments.done" => Some(VoiceEvent::FunctionCall {
                            call_id: v["call_id"].as_str().unwrap_or("").into(),
                            name: v["name"].as_str().unwrap_or("").into(),
                            arguments: v["arguments"].as_str().unwrap_or("{}").into(),
                        }),
                        "response.done" => {
                            responding = false;
                            if pending_create {
                                pending_create = false;
                                responding = true;
                                if sink.send(Message::Text(json!({"type": "response.create"}).to_string().into())).await.is_err() {
                                    let _ = ev_tx.send(VoiceEvent::Closed);
                                    break;
                                }
                            }
                            Some(VoiceEvent::ResponseDone)
                        }
                        "error" => Some(VoiceEvent::Error(format!("{} {}", v["error"]["code"].as_str().unwrap_or(""), v["error"]["message"].as_str().unwrap_or("")).trim().to_string())),
                        _ => None,
                    };
                    if let Some(e) = ev {
                        if ev_tx.send(e).is_err() { break; }
                    }
                }
                cmd = cmd_rx.recv() => {
                    let out: Vec<Value> = match cmd {
                        None | Some(VoiceCommand::Close) => { let _ = sink.send(Message::Close(None)).await; let _ = ev_tx.send(VoiceEvent::Closed); break; }
                        Some(VoiceCommand::Audio(pcm)) if ready => vec![json!({"type": "input_audio_buffer.append", "audio": b64(&pcm)})],
                        Some(VoiceCommand::Audio(_)) => vec![],
                        Some(VoiceCommand::FunctionOutput { call_id, output }) => {
                            let mut v = vec![json!({"type": "conversation.item.create", "item": {"type": "function_call_output", "call_id": call_id, "output": output}})];
                            if responding { pending_create = true } else { responding = true; v.push(json!({"type": "response.create"})) }
                            v
                        }
                        Some(VoiceCommand::Say(text)) => {
                            let mut v = vec![json!({"type": "conversation.item.create", "item": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}})];
                            if responding { pending_create = true } else { responding = true; v.push(json!({"type": "response.create"})) }
                            v
                        }
                        Some(VoiceCommand::Cancel) if responding => vec![json!({"type": "response.cancel"})],
                        Some(VoiceCommand::Cancel) => vec![],
                    };
                    for m in out {
                        if sink.send(Message::Text(m.to_string().into())).await.is_err() {
                            let _ = ev_tx.send(VoiceEvent::Closed);
                            return;
                        }
                    }
                }
            }
        }
    });
    Ok((cmd_tx, ev_rx))
}

#[cfg(test)]
mod tests {
    #[test]
    fn url_from_base() {
        let c = super::VoiceConfig::from_base("https://token-plan.maas.qwencloudapi.com/compatible-mode/v1", "k", "qwen-audio-3.0-realtime-plus");
        assert_eq!(c.url, "wss://token-plan.maas.qwencloudapi.com/api-ws/v1/realtime?model=qwen-audio-3.0-realtime-plus");
    }
}
