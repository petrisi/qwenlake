//! `qwenlake gen image|video|status`, `qwenlake tts`, `qwenlake asr`.
//! Prints `[artifact] <path>` for every saved file (the UI shows images inline).

use clap::Subcommand;
use ql_media::{Client, ImageRequest, TtsRequest, VideoRequest, artifacts_dir, stem};
use ql_provider::models;
use std::time::Duration;

#[derive(Subcommand)]
pub enum GenCmd {
    /// Generate or edit images (qwen-image-3.0-pro, wan2.7-image, wan2.7-image-pro).
    Image {
        prompt: String,
        #[arg(long)]
        model: Option<String>,
        /// qwen-image: "W*H" e.g. 1024*1024, 1536*1024; wan2.7: 1K, 2K, 4K (pro) or "W*H".
        #[arg(long)]
        size: Option<String>,
        #[arg(long, default_value_t = 1)]
        n: u32,
        #[arg(long)]
        seed: Option<u64>,
        /// Reference image(s) for editing (path or URL); repeatable.
        #[arg(long = "image")]
        images: Vec<String>,
        /// qwen-image only.
        #[arg(long)]
        negative: Option<String>,
        /// Disable automatic prompt rewriting (qwen-image).
        #[arg(long)]
        no_extend: bool,
    },
    /// Generate a video (wan3.0-video, happyhorse-1.1-t2v/i2v). Waits and downloads unless --detach.
    Video {
        prompt: String,
        #[arg(long)]
        model: Option<String>,
        /// First frame image (image-to-video).
        #[arg(long)]
        image: Option<String>,
        #[arg(long, default_value = "720P")]
        resolution: String,
        #[arg(long)]
        ratio: Option<String>,
        /// Seconds (wan3.0: 2-30; happyhorse: 3-15).
        #[arg(long, default_value_t = 5)]
        duration: i32,
        /// No soundtrack (wan3.0).
        #[arg(long)]
        no_audio: bool,
        #[arg(long)]
        seed: Option<u64>,
        /// Submit and print the task id without waiting.
        #[arg(long)]
        detach: bool,
        /// Max seconds to wait.
        #[arg(long, default_value_t = 900)]
        timeout: u64,
    },
    /// Check (or --wait for) a video task and download the result.
    Status {
        task_id: String,
        #[arg(long)]
        wait: bool,
    },
}

pub struct Media {
    pub client: Client,
}

fn role(r: &str, fallback: &str) -> String {
    let hour = chrono::Utc::now().format("%H").to_string().parse().unwrap_or(0);
    models::registry().role(r, hour).unwrap_or(fallback).to_string()
}

pub async fn generate(cmd: GenCmd, m: &Media) -> anyhow::Result<()> {
    let dir = artifacts_dir();
    match cmd {
        GenCmd::Image { prompt, model, size, n, seed, images, negative, no_extend } => {
            let model = model.unwrap_or_else(|| role("image", "qwen-image-3.0-pro"));
            let t = std::time::Instant::now();
            let r = m
                .client
                .image(&ImageRequest { model: model.clone(), prompt: prompt.clone(), images, size, n, seed, negative_prompt: negative, prompt_extend: !no_extend })
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            let base = stem(&prompt);
            for (i, url) in r.urls.iter().enumerate() {
                let name = if r.urls.len() > 1 { format!("{base}-{}", i + 1) } else { base.clone() };
                let p = m.client.download(url, &dir, &name).await.map_err(|e| anyhow::anyhow!(e))?;
                println!("[artifact] {}", p.display());
            }
            println!("{} image(s) from {model} in {:.1?}", r.urls.len(), t.elapsed());
        }
        GenCmd::Video { prompt, model, image, resolution, ratio, duration, no_audio, seed, detach, timeout } => {
            let model = model.unwrap_or_else(|| if image.is_some() { "happyhorse-1.1-i2v".into() } else { role("video", "wan3.0-video") });
            let id = m
                .client
                .video_submit(&VideoRequest { model: model.clone(), prompt: prompt.clone(), first_frame: image, resolution, ratio, duration, audio: !no_audio, seed })
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            println!("submitted {model} task {id}");
            if detach {
                println!("check with: qwenlake gen status {id} --wait");
                return Ok(());
            }
            wait_and_save(m, &id, &stem(&prompt), Duration::from_secs(timeout)).await?;
        }
        GenCmd::Status { task_id, wait } => {
            if wait {
                wait_and_save(m, &task_id, &format!("video-{task_id}"), Duration::from_secs(1800)).await?;
            } else {
                let st = m.client.task(&task_id).await.map_err(|e| anyhow::anyhow!(e))?;
                println!("{task_id}: {}{}", st.status, st.message.map(|m| format!(" ({m})")).unwrap_or_default());
                if let Some(url) = st.video_url {
                    let p = m.client.download(&url, &dir, &format!("video-{task_id}")).await.map_err(|e| anyhow::anyhow!(e))?;
                    println!("[artifact] {}", p.display());
                }
            }
        }
    }
    Ok(())
}

async fn wait_and_save(m: &Media, id: &str, name: &str, timeout: Duration) -> anyhow::Result<()> {
    let st = m
        .client
        .video_wait(id, timeout, |s, t| {
            println!("  {s} after {}s", t.as_secs());
        })
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let url = st.video_url.ok_or_else(|| anyhow::anyhow!("task succeeded without a video url"))?;
    let p = m.client.download(&url, &artifacts_dir(), name).await.map_err(|e| anyhow::anyhow!(e))?;
    println!("[artifact] {}", p.display());
    if let Some(d) = st.usage["output_video_duration"].as_f64().or(st.usage["duration"].as_f64()) {
        println!("video duration {d}s");
    }
    Ok(())
}

pub async fn tts(m: &Media, text: Option<String>, file: Option<String>, voice: String, format: String, rate: Option<f32>, instruction: Option<String>, out: Option<String>) -> anyhow::Result<()> {
    let text = match (text, file) {
        (Some(t), _) => t,
        (None, Some(f)) => std::fs::read_to_string(&f)?,
        (None, None) => anyhow::bail!("give text or --file"),
    };
    let model = role("tts", "qwen-audio-3.0-tts-plus");
    let url = m
        .client
        .tts(&TtsRequest { model, text: text.clone(), voice, format, sample_rate: 24000, rate, instruction })
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let p = match out {
        Some(o) => {
            let o = std::path::PathBuf::from(o);
            let dir = o.parent().filter(|d| !d.as_os_str().is_empty()).map(|d| d.to_path_buf()).unwrap_or_else(|| ".".into());
            let tmp = m.client.download(&url, &dir, &format!(".tts-{}", std::process::id())).await.map_err(|e| anyhow::anyhow!(e))?;
            std::fs::rename(&tmp, &o)?;
            o
        }
        None => m.client.download(&url, &artifacts_dir(), &stem(&text)).await.map_err(|e| anyhow::anyhow!(e))?,
    };
    println!("[artifact] {}", p.display());
    Ok(())
}

pub async fn asr(m: &Media, file: String, language: Option<String>) -> anyhow::Result<()> {
    let model = role("asr", "qwen-audio-3.0-asr-flash");
    let text = m.client.asr(&model, &file, language.as_deref()).await.map_err(|e| anyhow::anyhow!(e))?;
    println!("{text}");
    Ok(())
}
