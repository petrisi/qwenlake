//! Live realtime test with synthetic speech (no microphone needed):
//! TTS → 16 kHz PCM → realtime session → expect a `delegate` call → feed an agent result → spoken summary.
//! `cargo test -p ql-voice --test live -- --ignored --nocapture` (needs QWENLAKE_API_KEY)

use ql_voice::{VoiceCommand, VoiceConfig, VoiceEvent};
use std::time::Duration;

const BASE: &str = "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1";

async fn speech_16k(text: &str) -> Vec<i16> {
    let key = std::env::var("QWENLAKE_API_KEY").unwrap();
    let c = ql_media::Client::new(BASE, &key).unwrap();
    let mut rx = c.tts_stream(&ql_media::TtsRequest {
        model: "qwen-audio-3.0-tts-plus".into(),
        text: text.into(),
        voice: "longanlufeng".into(),
        format: "pcm".into(),
        sample_rate: 24000,
        rate: None,
        instruction: None,
    });
    let mut pcm24 = vec![];
    while let Some(chunk) = rx.recv().await {
        pcm24.extend(chunk.unwrap());
    }
    let mut out = vec![];
    ql_audio::Resampler::new(24_000, 16_000).process(&ql_audio::i16_to_f32(&pcm24), &mut out);
    ql_audio::f32_to_i16(&out)
}

#[tokio::test]
#[ignore]
async fn live_realtime_delegates_and_summarizes() {
    let key = std::env::var("QWENLAKE_API_KEY").expect("QWENLAKE_API_KEY");
    let speech = speech_16k("Hey, could you check how much free disk space I have on this machine?").await;
    eprintln!("synthetic speech: {:.1}s", speech.len() as f32 / 16000.0);
    let cfg = VoiceConfig::from_base(BASE, &key, "qwen-audio-3.0-realtime-plus");
    let (tx, mut rx) = ql_voice::connect(cfg).await.unwrap();

    let wait = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<VoiceEvent>, secs| {
        let _ = rx;
        Duration::from_secs(secs)
    };
    // Ready
    loop {
        match tokio::time::timeout(wait(&mut rx, 15), rx.recv()).await.unwrap() {
            Some(VoiceEvent::Ready) => break,
            Some(VoiceEvent::Error(e)) => panic!("{e}"),
            Some(_) => {}
            None => panic!("closed"),
        }
    }
    // Stream speech in 100 ms chunks (paced), then 1.5 s of silence for the VAD.
    for chunk in speech.chunks(1600).chain(std::iter::repeat_n(&[0i16; 1600][..], 15)) {
        tx.send(VoiceCommand::Audio(chunk.to_vec())).unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let (mut user, mut call, mut audio_samples, mut said) = (String::new(), None, 0usize, vec![]);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut phase = 0;
    while tokio::time::Instant::now() < deadline {
        let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await else { break };
        match ev {
            VoiceEvent::UserTranscript(t) => {
                eprintln!("  user: {t}");
                user = t;
            }
            VoiceEvent::FunctionCall { call_id, name, arguments } => {
                eprintln!("  call {name}({arguments})");
                tx.send(VoiceCommand::FunctionOutput { call_id: call_id.clone(), output: r#"{"status":"handed to the agent"}"#.into() }).unwrap();
                call = Some((name, arguments));
            }
            VoiceEvent::Audio(a) => audio_samples += a.len(),
            VoiceEvent::AssistantTranscript(t) => {
                eprintln!("  assistant: {t}");
                said.push(t);
            }
            VoiceEvent::ResponseDone if call.is_some() && phase == 0 && said.len() >= 2 => {
                phase = 1;
                tokio::time::sleep(Duration::from_millis(300)).await;
                tx.send(VoiceCommand::Say("[agent result] Disk check done: the root filesystem / is 62% full with 180 GB free; /home has 410 GB free.".into())).unwrap();
            }
            VoiceEvent::ResponseDone if phase == 1 && said.len() >= 2 => break,
            VoiceEvent::Error(e) => eprintln!("  error: {e}"),
            VoiceEvent::Closed => break,
            _ => {}
        }
    }
    let _ = tx.send(VoiceCommand::Close);
    eprintln!("assistant audio: {:.1}s", audio_samples as f32 / 24000.0);
    assert!(user.to_lowercase().contains("disk"), "transcript: {user}");
    let (name, args) = call.expect("delegate call");
    assert_eq!(name, "delegate");
    assert!(args.to_lowercase().contains("disk"));
    assert!(audio_samples > 24_000, "should speak");
    assert!(said.iter().any(|s| s.contains("180")), "summary should mention the result: {said:?}");
}

/// Dictation path: 16 kHz PCM (as captured from the microphone) → WAV → ASR.
#[tokio::test]
#[ignore]
async fn live_dictation_pcm_asr() {
    let key = std::env::var("QWENLAKE_API_KEY").expect("QWENLAKE_API_KEY");
    let pcm = speech_16k("Please rename the config file to settings dot toml and restart the service.").await;
    let c = ql_media::Client::new(BASE, &key).unwrap();
    let t = c.asr_pcm("qwen-audio-3.0-asr-flash", &pcm, Some("en")).await.unwrap();
    eprintln!("transcript: {t}");
    let l = t.to_lowercase();
    assert!(l.contains("rename") && l.contains("restart"));
}
