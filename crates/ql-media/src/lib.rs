//! QwenCloud media APIs (DashScope-native JSON on the Token Plan host): image generation
//! (sync), video generation (async task + polling), text-to-speech and speech recognition.
//! Local files are sent as data URIs; results (24 h URLs) are downloaded right away.

use base64::Engine;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub type Result<T> = std::result::Result<T, String>;

pub struct Client {
    http: reqwest::Client,
    base: String,
    key: String,
}

impl Client {
    /// `base` may be the host root or the OpenAI-compatible URL (`…/compatible-mode/v1`).
    pub fn new(base: &str, key: &str) -> Result<Self> {
        let base = base.trim_end_matches('/').trim_end_matches("/compatible-mode/v1").to_string();
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .user_agent(concat!("qwenlake/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { http, base, key: key.into() })
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let resp = req.bearer_auth(&self.key).send().await.map_err(|e| e.to_string())?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::String(text.clone()));
        if !status.is_success() || v.get("code").and_then(|c| c.as_str()).is_some_and(|c| !c.is_empty()) {
            let code = v["code"].as_str().unwrap_or("");
            let msg = v["message"].as_str().unwrap_or(&text);
            return Err(format!("HTTP {}: {code} {msg}", status.as_u16()).trim().to_string());
        }
        Ok(v)
    }

    async fn post(&self, path: &str, body: &Value, asynchronous: bool) -> Result<Value> {
        let mut r = self.http.post(format!("{}{path}", self.base)).json(body);
        if asynchronous {
            r = r.header("X-DashScope-Async", "enable");
        }
        self.send(r).await
    }

    // ------------------------------------------------------------------ images

    /// Text-to-image or image editing (reference images as paths, URLs or data URIs).
    pub async fn image(&self, req: &ImageRequest) -> Result<ImageResult> {
        let mut content: Vec<Value> = vec![];
        for img in &req.images {
            content.push(json!({ "image": to_data_uri(img)? }));
        }
        content.push(json!({ "text": req.prompt }));
        let mut params = serde_json::Map::new();
        if let Some(s) = &req.size {
            params.insert("size".into(), json!(s));
        }
        params.insert("n".into(), json!(req.n.max(1)));
        if let Some(s) = req.seed {
            params.insert("seed".into(), json!(s));
        }
        params.insert("watermark".into(), json!(false));
        // qwen-image supports negative_prompt / prompt_extend; wan2.7 does not.
        if req.model.starts_with("qwen-image") {
            if let Some(n) = &req.negative_prompt {
                params.insert("negative_prompt".into(), json!(n));
            }
            params.insert("prompt_extend".into(), json!(req.prompt_extend));
        }
        let body = json!({
            "model": req.model,
            "input": {"messages": [{"role": "user", "content": content}]},
            "parameters": params,
        });
        let v = self.post("/api/v1/services/aigc/multimodal-generation/generation", &body, false).await?;
        let urls: Vec<String> = v["output"]["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|c| c["message"]["content"].as_array().cloned().unwrap_or_default())
            .filter_map(|p| p["image"].as_str().map(String::from))
            .collect();
        if urls.is_empty() {
            return Err(format!("no image in response: {}", truncate(&v.to_string(), 300)));
        }
        Ok(ImageResult { urls, usage: v["usage"].clone() })
    }

    // ------------------------------------------------------------------ video

    pub async fn video_submit(&self, req: &VideoRequest) -> Result<String> {
        let mut input = json!({ "prompt": req.prompt });
        if let Some(f) = &req.first_frame {
            input["media"] = json!([{ "type": "first_frame", "url": to_data_uri(f)? }]);
        }
        let mut params = json!({ "resolution": req.resolution, "duration": req.duration, "watermark": false });
        if let Some(s) = req.seed {
            params["seed"] = json!(s);
        }
        if !req.model.ends_with("-i2v") {
            if let Some(r) = &req.ratio {
                params["ratio"] = json!(r);
            }
        }
        if req.model.starts_with("wan") {
            params["audio"] = json!(req.audio);
            params["prompt_extend"] = json!(true);
        }
        let body = json!({ "model": req.model, "input": input, "parameters": params });
        let v = self.post("/api/v1/services/aigc/video-generation/video-synthesis", &body, true).await?;
        v["output"]["task_id"].as_str().map(String::from).ok_or_else(|| format!("no task_id: {}", truncate(&v.to_string(), 300)))
    }

    pub async fn task(&self, task_id: &str) -> Result<TaskStatus> {
        let v = self.send(self.http.get(format!("{}/api/v1/tasks/{task_id}", self.base))).await?;
        let o = &v["output"];
        Ok(TaskStatus {
            status: o["task_status"].as_str().unwrap_or("UNKNOWN").to_string(),
            video_url: o["video_url"].as_str().map(String::from),
            message: o["message"].as_str().map(|m| format!("{} {m}", o["code"].as_str().unwrap_or("")).trim().to_string()),
            usage: v["usage"].clone(),
        })
    }

    /// Poll until the task finishes (15 s, ×1.5 backoff capped at 30 s). `progress` gets status updates.
    pub async fn video_wait(&self, task_id: &str, timeout: Duration, mut progress: impl FnMut(&str, Duration)) -> Result<TaskStatus> {
        let start = std::time::Instant::now();
        let mut delay = Duration::from_secs(15);
        loop {
            let st = self.task(task_id).await?;
            progress(&st.status, start.elapsed());
            match st.status.as_str() {
                "SUCCEEDED" => return Ok(st),
                "FAILED" | "CANCELED" | "UNKNOWN" => return Err(format!("video task {}: {}", st.status, st.message.unwrap_or_default())),
                _ => {}
            }
            if start.elapsed() + delay > timeout {
                return Err(format!("video task {task_id} still {} after {:?}; check later with `qwenlake gen status {task_id}`", st.status, start.elapsed()));
            }
            tokio::time::sleep(delay).await;
            delay = (delay.mul_f32(1.5)).min(Duration::from_secs(30));
        }
    }

    // ------------------------------------------------------------------ speech

    /// Text-to-speech; returns the audio URL (download it with `download`).
    pub async fn tts(&self, req: &TtsRequest) -> Result<String> {
        let mut input = json!({ "text": req.text, "voice": req.voice, "format": req.format, "sample_rate": req.sample_rate });
        if let Some(r) = req.rate {
            input["rate"] = json!(r);
        }
        if let Some(i) = &req.instruction {
            input["instruction"] = json!(i);
        }
        let body = json!({ "model": req.model, "input": input });
        let v = self.post("/api/v1/services/audio/tts/SpeechSynthesizer", &body, false).await?;
        v["output"]["audio"]["url"].as_str().map(String::from).ok_or_else(|| format!("no audio url: {}", truncate(&v.to_string(), 300)))
    }

    /// Streaming TTS: 24 kHz mono PCM16 chunks as they are synthesized (SSE). Dropping the
    /// receiver stops the request.
    pub fn tts_stream(&self, req: &TtsRequest) -> tokio::sync::mpsc::Receiver<Result<Vec<i16>>> {
        use futures::StreamExt;
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let mut input = json!({ "text": req.text, "voice": req.voice, "format": "pcm", "sample_rate": 24000 });
        if let Some(r) = req.rate {
            input["rate"] = json!(r);
        }
        if let Some(i) = &req.instruction {
            input["instruction"] = json!(i);
        }
        let body = json!({ "model": req.model, "input": input });
        let r = self
            .http
            .post(format!("{}/api/v1/services/audio/tts/SpeechSynthesizer", self.base))
            .bearer_auth(&self.key)
            .header("X-DashScope-SSE", "enable")
            .json(&body);
        tokio::spawn(async move {
            let resp = match r.send().await {
                Ok(r) if r.status().is_success() => r,
                Ok(r) => {
                    let st = r.status().as_u16();
                    let t = r.text().await.unwrap_or_default();
                    let _ = tx.send(Err(format!("HTTP {st}: {}", truncate(&t, 300)))).await;
                    return;
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string())).await;
                    return;
                }
            };
            let mut stream = resp.bytes_stream();
            let mut sse = ql_provider::sse::SseParser::default();
            while let Some(chunk) = stream.next().await {
                let Ok(chunk) = chunk else { break };
                for data in sse.push(&chunk) {
                    let v: Value = serde_json::from_str(&data).unwrap_or_default();
                    if let Some(code) = v["code"].as_str().filter(|c| !c.is_empty()) {
                        let _ = tx.send(Err(format!("{code} {}", v["message"].as_str().unwrap_or("")))).await;
                        return;
                    }
                    if let Some(b64) = v["output"]["audio"]["data"].as_str().filter(|d| !d.is_empty()) {
                        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            let pcm: Vec<i16> = bytes.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
                            if tx.send(Ok(pcm)).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        });
        rx
    }

    /// Speech recognition of a local file or URL (≤ 5 minutes).
    pub async fn asr(&self, model: &str, audio: &str, language: Option<&str>) -> Result<String> {
        let ext = Path::new(audio).extension().and_then(|e| e.to_str()).unwrap_or("mp3").to_ascii_lowercase();
        self.asr_data(model, &to_data_uri(audio)?, &ext, language).await
    }

    /// Recognize in-memory 16 kHz mono PCM16 (e.g. a push-to-talk recording).
    pub async fn asr_pcm(&self, model: &str, pcm: &[i16], language: Option<&str>) -> Result<String> {
        let mut wav = Vec::with_capacity(44 + pcm.len() * 2);
        let n = (pcm.len() * 2) as u32;
        for part in [&b"RIFF"[..], &(36 + n).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes(),
            &16000u32.to_le_bytes(), &32000u32.to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &n.to_le_bytes()] {
            wav.extend_from_slice(part);
        }
        for x in pcm {
            wav.extend_from_slice(&x.to_le_bytes());
        }
        let uri = format!("data:audio/wav;base64,{}", base64::engine::general_purpose::STANDARD.encode(wav));
        self.asr_data(model, &uri, "wav", language).await
    }

    async fn asr_data(&self, model: &str, data_uri: &str, ext: &str, language: Option<&str>) -> Result<String> {
        let audio = data_uri;
        let mut params = json!({ "format": ext });
        if let Some(l) = language {
            params["language_hints"] = json!([l]);
        }
        let body = json!({
            "model": model,
            "input": {"messages": [{"role": "user", "content": [{"type": "input_audio", "input_audio": {"data": audio}}]}]},
            "parameters": params,
        });
        let v = self.post("/api/v1/services/aigc/multimodal-generation/generation", &body, false).await?;
        v["output"]["text"]
            .as_str()
            .or_else(|| v["output"]["sentence"]["text"].as_str())
            .or_else(|| v["output"]["choices"][0]["message"]["content"][0]["text"].as_str())
            .map(String::from)
            .ok_or_else(|| format!("no transcript: {}", truncate(&v.to_string(), 300)))
    }

    /// Download a result URL into `dir` (file name from `stem` + the URL's extension).
    pub async fn download(&self, url: &str, dir: &Path, stem: &str) -> Result<PathBuf> {
        let ext = url.split('?').next().and_then(|u| u.rsplit('.').next()).filter(|e| e.len() <= 5 && !e.contains('/')).unwrap_or("bin");
        let bytes = self.http.get(url).send().await.and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
        write_new(dir, stem, ext, &bytes).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct ImageRequest {
    pub model: String,
    pub prompt: String,
    pub images: Vec<String>,
    pub size: Option<String>,
    pub n: u32,
    pub seed: Option<u64>,
    pub negative_prompt: Option<String>,
    pub prompt_extend: bool,
}

#[derive(Debug)]
pub struct ImageResult {
    pub urls: Vec<String>,
    pub usage: Value,
}

#[derive(Debug, Clone)]
pub struct VideoRequest {
    pub model: String,
    pub prompt: String,
    pub first_frame: Option<String>,
    pub resolution: String,
    pub ratio: Option<String>,
    pub duration: i32,
    pub audio: bool,
    pub seed: Option<u64>,
}

#[derive(Debug)]
pub struct TaskStatus {
    pub status: String,
    pub video_url: Option<String>,
    pub message: Option<String>,
    pub usage: Value,
}

#[derive(Debug, Clone)]
pub struct TtsRequest {
    pub model: String,
    pub text: String,
    pub voice: String,
    pub format: String,
    pub sample_rate: u32,
    pub rate: Option<f32>,
    pub instruction: Option<String>,
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub fn mime(path: &str) -> &'static str {
    match Path::new(path).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("ogg" | "opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("webm") => "audio/webm",
        Some("aac") => "audio/aac",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

/// URLs and data URIs pass through; local files become `data:<mime>;base64,…`.
pub fn to_data_uri(src: &str) -> Result<String> {
    if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("data:") || src.starts_with("oss://") {
        return Ok(src.to_string());
    }
    let bytes = std::fs::read(src).map_err(|e| format!("{src}: {e}"))?;
    if bytes.len() > 20 * 1024 * 1024 {
        return Err(format!("{src}: {} MB is over the 20 MB limit for inline uploads", bytes.len() / 1_048_576));
    }
    Ok(format!("data:{};base64,{}", mime(src), base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Where generated files go: `QWENLAKE_ARTIFACTS` (set per session by qwenlake), else a dated CLI folder.
pub fn artifacts_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("QWENLAKE_ARTIFACTS") {
        return PathBuf::from(d);
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("qwenlake")
        .join("artifacts")
        .join(format!("cli-{}", chrono::Local::now().format("%Y%m%d")))
}

/// Write `bytes` to a NEW file `dir/<stem>.<ext>`, or `<stem>-2.<ext>`, `-3`, … if that name is
/// taken: never overwrites, so parallel runs with the same name each keep their file.
pub fn write_new(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    for n in 1..10_000 {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other(format!("no free file name for {stem}.{ext} in {}", dir.display())))
}

/// File stem from a prompt: `20261205-1432-lighthouse-at-dusk`.
pub fn stem(prompt: &str) -> String {
    let mut slug = String::new();
    for c in prompt.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 40 {
            break;
        }
    }
    format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), slug.trim_end_matches('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_files_never_overwrite() {
        let d = std::env::temp_dir().join(format!("ql-media-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // two runs with the same prompt in the same second: two files
        let ps: Vec<PathBuf> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8).map(|i| { let d = &d; s.spawn(move || write_new(d, "20261209-120000-a-cat", "png", format!("img{i}").as_bytes()).unwrap()) }).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let mut names: Vec<String> = ps.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 8, "{names:?}");
        assert!(names.contains(&"20261209-120000-a-cat.png".to_string()) && names.contains(&"20261209-120000-a-cat-2.png".to_string()));
        let mut contents: Vec<String> = ps.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
        contents.sort();
        contents.dedup();
        assert_eq!(contents.len(), 8);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn data_uris_and_names() {
        let p = std::env::temp_dir().join(format!("ql-media-{}.mp3", std::process::id()));
        std::fs::write(&p, b"ID3abc").unwrap();
        assert_eq!(to_data_uri(p.to_str().unwrap()).unwrap(), "data:audio/mpeg;base64,SUQzYWJj");
        assert_eq!(to_data_uri("https://x/y.png").unwrap(), "https://x/y.png");
        assert!(stem("A lighthouse at dusk, watercolor!").ends_with("-a-lighthouse-at-dusk-watercolor"));
        let c = Client::new("https://token-plan.maas.qwencloudapi.com/compatible-mode/v1/", "k").unwrap();
        assert_eq!(c.base, "https://token-plan.maas.qwencloudapi.com");
        let _ = std::fs::remove_file(p);
    }
}
