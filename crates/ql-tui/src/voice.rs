//! Voice in the UI: push-to-talk dictation (ASR), spoken replies (streaming TTS) and the realtime
//! voice front end that delegates work to the agent and speaks the results.

use ql_audio::{Mic, Player};
use ql_core::Command;
use ql_voice::{VoiceCommand, VoiceEvent};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone)]
pub struct VoiceSetup {
    pub base_url: String,
    pub key: String,
    pub asr_model: String,
    pub tts_model: String,
    pub tts_voice: String,
    pub realtime_model: String,
    pub realtime_voice: String,
    pub language: Option<String>,
    /// Keep the microphone open while the assistant speaks (needs headphones).
    pub full_duplex: bool,
    pub turn_detection: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    ToggleDictation,
    ToggleRealtime,
    ToggleSpeak,
    StopAudio,
}

/// Messages from voice tasks to the UI loop.
pub enum Ui {
    Notice(String),
    Error(String),
    Dictated(String),
    Heard(String),
    Spoke(String),
    Delegate(String),
    RealtimeReady,
    RealtimeClosed,
}

struct Realtime {
    tx: UnboundedSender<VoiceCommand>,
    /// A delegated task is running; speak its result when the turn ends.
    pending: bool,
}

pub struct Voice {
    setup: VoiceSetup,
    ui: UnboundedSender<Ui>,
    player: Option<Player>,
    dictation: Option<(Mic, Arc<Mutex<Vec<i16>>>, Instant)>,
    pub speak: bool,
    rt: Option<Realtime>,
}

impl Voice {
    pub fn new(setup: VoiceSetup, ui: UnboundedSender<Ui>) -> Self {
        Self { setup, ui, player: None, dictation: None, speak: false, rt: None }
    }

    fn player(&mut self) -> Option<Player> {
        if self.player.is_none() {
            match Player::start() {
                Ok(p) => self.player = Some(p),
                Err(e) => {
                    let _ = self.ui.send(Ui::Error(format!("speaker: {e}")));
                }
            }
        }
        self.player.clone()
    }

    fn media(&self) -> Option<ql_media::Client> {
        ql_media::Client::new(&self.setup.base_url, &self.setup.key).ok()
    }

    /// Status-bar text.
    pub fn status(&self) -> String {
        let mut parts = vec![];
        if let Some((_, buf, t)) = &self.dictation {
            let secs = buf.lock().map(|b| b.len() as f32 / 16_000.0).unwrap_or(t.elapsed().as_secs_f32());
            parts.push(format!("● rec {secs:.1}s (F4 stop)"));
        }
        if let Some(rt) = &self.rt {
            parts.push(if rt.pending { "🎙 voice · agent working".into() } else { "🎙 voice".to_string() });
        }
        if self.speak {
            parts.push("🔊 speak".into());
        }
        if self.player.as_ref().is_some_and(|p| p.is_playing()) {
            parts.push("♪ Esc to stop".into());
        }
        parts.join(" · ")
    }

    pub fn is_realtime(&self) -> bool {
        self.rt.is_some()
    }

    pub fn act(&mut self, a: Action) {
        match a {
            Action::ToggleDictation => self.toggle_dictation(),
            Action::ToggleSpeak => {
                self.speak = !self.speak;
                let _ = self.ui.send(Ui::Notice(format!("spoken replies {}", if self.speak { "on (Esc stops playback)" } else { "off" })));
            }
            Action::ToggleRealtime => self.toggle_realtime(),
            Action::StopAudio => {
                if let Some(p) = &self.player {
                    p.clear();
                }
                if let Some(rt) = &self.rt {
                    let _ = rt.tx.send(VoiceCommand::Cancel);
                }
            }
        }
    }

    fn toggle_dictation(&mut self) {
        if let Some((mic, buf, _)) = self.dictation.take() {
            drop(mic);
            let pcm = std::mem::take(&mut *buf.lock().unwrap());
            if pcm.len() < 16_000 / 3 {
                let _ = self.ui.send(Ui::Notice("recording too short".into()));
                return;
            }
            let (ui, setup, client) = (self.ui.clone(), self.setup.clone(), self.media());
            let _ = ui.send(Ui::Notice(format!("transcribing {:.1}s…", pcm.len() as f32 / 16_000.0)));
            tokio::spawn(async move {
                let Some(c) = client else { return };
                match c.asr_pcm(&setup.asr_model, &pcm, setup.language.as_deref()).await {
                    Ok(t) if !t.trim().is_empty() => {
                        let _ = ui.send(Ui::Dictated(t.trim().to_string()));
                    }
                    Ok(_) => {
                        let _ = ui.send(Ui::Notice("no speech recognized".into()));
                    }
                    Err(e) => {
                        let _ = ui.send(Ui::Error(format!("speech recognition: {e}")));
                    }
                }
            });
            return;
        }
        if self.rt.is_some() {
            let _ = self.ui.send(Ui::Notice("dictation is off while voice mode is on".into()));
            return;
        }
        match Mic::start() {
            Ok(mut mic) => {
                let buf = Arc::new(Mutex::new(Vec::new()));
                let b = buf.clone();
                // Drain the microphone into the buffer; the task ends when the Mic is dropped.
                let mut chunks = std::mem::replace(&mut mic.chunks, tokio::sync::mpsc::unbounded_channel().1);
                tokio::spawn(async move {
                    while let Some(c) = chunks.recv().await {
                        let mut g = b.lock().unwrap();
                        if g.len() < 16_000 * 300 {
                            g.extend(c);
                        }
                    }
                });
                let _ = self.ui.send(Ui::Notice(format!("recording from {} — press F4 to stop", mic.device)));
                self.dictation = Some((mic, buf, Instant::now()));
            }
            Err(e) => {
                let _ = self.ui.send(Ui::Error(format!("microphone: {e}")));
            }
        }
    }

    fn toggle_realtime(&mut self) {
        if let Some(rt) = self.rt.take() {
            let _ = rt.tx.send(VoiceCommand::Close);
            if let Some(p) = &self.player {
                p.clear();
            }
            let _ = self.ui.send(Ui::Notice("voice mode off".into()));
            return;
        }
        if self.dictation.is_some() {
            self.toggle_dictation();
        }
        let Some(player) = self.player() else { return };
        let mut cfg = ql_voice::VoiceConfig::from_base(&self.setup.base_url, &self.setup.key, &self.setup.realtime_model);
        cfg.voice = self.setup.realtime_voice.clone();
        cfg.language = self.setup.language.clone();
        cfg.turn_detection = self.setup.turn_detection.clone();
        let (ui, full_duplex) = (self.ui.clone(), self.setup.full_duplex);
        let (my_tx, mut my_rx) = tokio::sync::mpsc::unbounded_channel::<VoiceCommand>();
        self.rt = Some(Realtime { tx: my_tx, pending: false });
        let _ = ui.send(Ui::Notice("connecting voice mode…".into()));
        tokio::spawn(async move {
            let (tx, mut rx) = match ql_voice::connect(cfg).await {
                Ok(c) => c,
                Err(e) => {
                    let _ = ui.send(Ui::Error(e));
                    let _ = ui.send(Ui::RealtimeClosed);
                    return;
                }
            };
            // Forward UI commands (Say, Close, Cancel) to the session.
            let fwd = tx.clone();
            tokio::spawn(async move {
                while let Some(c) = my_rx.recv().await {
                    let close = matches!(c, VoiceCommand::Close);
                    if fwd.send(c).is_err() || close {
                        break;
                    }
                }
                let _ = fwd.send(VoiceCommand::Close);
            });
            let mut mic: Option<Mic> = None;
            while let Some(ev) = rx.recv().await {
                match ev {
                    VoiceEvent::Ready => match Mic::start() {
                        Ok(mut m) => {
                            let mut chunks = std::mem::replace(&mut m.chunks, tokio::sync::mpsc::unbounded_channel().1);
                            let (tx2, p2) = (tx.clone(), player.clone());
                            tokio::spawn(async move {
                                while let Some(c) = chunks.recv().await {
                                    // Half-duplex: don't let the assistant hear itself through the speakers.
                                    let c = if !full_duplex && p2.is_playing() { vec![0i16; c.len()] } else { c };
                                    if tx2.send(VoiceCommand::Audio(c)).is_err() {
                                        break;
                                    }
                                }
                            });
                            let _ = ui.send(Ui::Notice(format!("voice mode on ({}) — just talk; /voice or F6 to stop", m.device)));
                            let _ = ui.send(Ui::RealtimeReady);
                            mic = Some(m);
                        }
                        Err(e) => {
                            let _ = ui.send(Ui::Error(format!("microphone: {e}")));
                            let _ = tx.send(VoiceCommand::Close);
                        }
                    },
                    VoiceEvent::SpeechStarted => player.clear(),
                    VoiceEvent::Audio(a) => player.push(&a),
                    VoiceEvent::UserTranscript(t) => {
                        let _ = ui.send(Ui::Heard(t));
                    }
                    VoiceEvent::AssistantTranscript(t) => {
                        let _ = ui.send(Ui::Spoke(t));
                    }
                    VoiceEvent::FunctionCall { call_id, name, arguments } => {
                        let task = serde_json::from_str::<serde_json::Value>(&arguments).ok().and_then(|v| v["task"].as_str().map(String::from)).unwrap_or(arguments);
                        let out = if name == "delegate" {
                            let _ = ui.send(Ui::Delegate(task));
                            r#"{"status":"handed to the agent; you will receive an [agent result] message when it is done"}"#
                        } else {
                            r#"{"error":"unknown tool"}"#
                        };
                        let _ = tx.send(VoiceCommand::FunctionOutput { call_id, output: out.into() });
                    }
                    VoiceEvent::Error(e) => {
                        let _ = ui.send(Ui::Error(format!("voice: {e}")));
                    }
                    VoiceEvent::Closed => break,
                    VoiceEvent::ResponseDone => {}
                }
            }
            drop(mic);
            let _ = ui.send(Ui::RealtimeClosed);
        });
    }

    /// A delegated task was submitted to the agent.
    pub fn delegated(&mut self) {
        if let Some(rt) = &mut self.rt {
            rt.pending = true;
        }
    }

    pub fn closed(&mut self) {
        self.rt = None;
    }

    fn rt_tx(&mut self) -> Option<UnboundedSender<VoiceCommand>> {
        self.rt.as_ref().map(|r| r.tx.clone())
    }

    /// The agent finished a turn with `text` as its final answer.
    pub fn turn_finished(&mut self, text: &str, core: &UnboundedSender<Command>) {
        let _ = core;
        if text.trim().is_empty() {
            return;
        }
        if self.rt.as_ref().is_some_and(|r| r.pending) {
            if let Some(tx) = self.rt_tx() {
                let summary: String = text.chars().take(2500).collect();
                let _ = tx.send(VoiceCommand::Say(format!("[agent result] {summary}")));
            }
            if let Some(rt) = &mut self.rt {
                rt.pending = false;
            }
            return;
        }
        if self.speak && self.rt.is_none() {
            let Some(player) = self.player() else { return };
            let Some(client) = self.media() else { return };
            let req = ql_media::TtsRequest {
                model: self.setup.tts_model.clone(),
                text: speakable(text),
                voice: self.setup.tts_voice.clone(),
                format: "pcm".into(),
                sample_rate: 24_000,
                rate: None,
                instruction: None,
            };
            let ui = self.ui.clone();
            tokio::spawn(async move {
                let mut rx = client.tts_stream(&req);
                while let Some(chunk) = rx.recv().await {
                    match chunk {
                        Ok(pcm) => player.push(&pcm),
                        Err(e) => {
                            let _ = ui.send(Ui::Error(format!("speech: {e}")));
                            break;
                        }
                    }
                }
            });
        }
    }
}

/// Make an answer suitable for reading aloud: drop code blocks and markdown, cap the length.
pub fn speakable(md: &str) -> String {
    let mut out = String::new();
    let mut in_code = false;
    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            if !in_code {
                out.push_str(" (code shown on screen.) ");
            }
            in_code = !in_code;
            continue;
        }
        if in_code || line.trim_start().starts_with('|') {
            continue;
        }
        let l: String = line.chars().filter(|c| !matches!(c, '*' | '#' | '`' | '_' | '>')).collect();
        out.push_str(l.trim());
        out.push(' ');
    }
    let s = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 1200 {
        let cut: String = s.chars().take(1200).collect();
        format!("{}… The rest is on screen.", cut.rsplit_once(". ").map(|(a, _)| a).unwrap_or(&cut))
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn speakable_drops_code_and_markdown() {
        let s = super::speakable("## Done\n\nFixed **two** files:\n\n```rust\nfn x() {}\n```\n\n| a | b |\n|---|---|\n\nAll `tests` pass.");
        assert_eq!(s, "Done Fixed two files: (code shown on screen.) All tests pass.");
    }
}
