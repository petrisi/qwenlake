//! Microphone capture and speaker playback (cpal: ALSA/PipeWire on Linux, WASAPI on Windows,
//! CoreAudio on macOS), with resampling to the rates the QwenCloud speech models use:
//! capture → 16 kHz mono PCM16, playback ← 24 kHz mono PCM16 (any rate via `push_at`).
//! Each cpal stream lives on its own thread (streams are not `Send` on every platform).

#[cfg(feature = "devices")]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(feature = "devices")]
use std::sync::mpsc;

pub type Result<T> = std::result::Result<T, String>;

/// Returned by `Mic::start` / `Player::start` in builds without audio devices (no ALSA needed).
pub const NO_DEVICES: &str = "this qwenlake build has no microphone/speaker support (built without the `audio` feature)";

pub const MIC_RATE: u32 = 16_000;
pub const SPEAKER_RATE: u32 = 24_000;

/// Streaming linear resampler (good enough for speech).
pub struct Resampler {
    from: u32,
    to: u32,
    pos: f64,
    last: f32,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self { from, to, pos: 0.0, last: 0.0 }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.from == self.to {
            out.extend_from_slice(input);
            return;
        }
        let step = self.from as f64 / self.to as f64;
        // `pos` indexes into [last, input...]: 0 = last sample of the previous block.
        let n = input.len() as f64;
        while self.pos < n {
            let i = self.pos.floor() as usize;
            let frac = (self.pos - i as f64) as f32;
            let a = if i == 0 { self.last } else { input[i - 1] };
            let b = input.get(i).copied().unwrap_or(a);
            out.push(a + (b - a) * frac);
            self.pos += step;
        }
        self.pos -= n;
        if let Some(&l) = input.last() {
            self.last = l;
        }
    }
}

pub fn i16_to_f32(s: &[i16]) -> Vec<f32> {
    s.iter().map(|&x| x as f32 / 32768.0).collect()
}

pub fn f32_to_i16(s: &[f32]) -> Vec<i16> {
    s.iter().map(|&x| (x.clamp(-1.0, 1.0) * 32767.0) as i16).collect()
}

/// RIFF/WAVE (PCM16 mono) for speech recognition uploads.
pub fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

/// Root-mean-square level of a chunk (0..1), for a level meter / silence checks.
pub fn rms(s: &[i16]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|&x| (x as f32 / 32768.0).powi(2)).sum::<f32>() / s.len() as f32).sqrt()
}

// ------------------------------------------------------------------ capture

/// Live microphone capture. Chunks of ~100 ms, 16 kHz mono PCM16, arrive on `chunks`.
pub struct Mic {
    stop: Arc<AtomicBool>,
    pub chunks: tokio::sync::mpsc::UnboundedReceiver<Vec<i16>>,
    pub device: String,
}

impl Mic {
    #[cfg(not(feature = "devices"))]
    pub fn start() -> Result<Self> {
        Err(NO_DEVICES.into())
    }

    #[cfg(feature = "devices")]
    pub fn start() -> Result<Self> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<String>>();
        let stop2 = stop.clone();
        std::thread::Builder::new()
            .name("ql-mic".into())
            .spawn(move || {
                let r = (|| -> Result<(cpal::Stream, String)> {
                    let host = cpal::default_host();
                    let dev = host.default_input_device().ok_or("no microphone found")?;
                    let name = dev.description().map(|d| d.to_string()).unwrap_or_else(|_| "default".into());
                    let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
                    let channels = cfg.channels() as usize;
                    let mut rs = Resampler::new(cfg.sample_rate(), MIC_RATE);
                    let mut pending: Vec<f32> = vec![];
                    let mut emit = move |mono: Vec<f32>| {
                        rs.process(&mono, &mut pending);
                        while pending.len() >= 1600 {
                            let chunk: Vec<f32> = pending.drain(..1600).collect();
                            let _ = tx.send(f32_to_i16(&chunk));
                        }
                    };
                    let err = |e: cpal::Error| eprintln!("microphone: {e}");
                    let stream = match cfg.sample_format() {
                        cpal::SampleFormat::F32 => dev.build_input_stream(
                            cfg.config(),
                            move |d: &[f32], _: &_| emit(d.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect()),
                            err,
                            None,
                        ),
                        cpal::SampleFormat::I16 => dev.build_input_stream(
                            cfg.config(),
                            move |d: &[i16], _: &_| emit(d.chunks(channels).map(|f| f.iter().map(|&x| x as f32 / 32768.0).sum::<f32>() / channels as f32).collect()),
                            err,
                            None,
                        ),
                        cpal::SampleFormat::I32 => dev.build_input_stream(
                            cfg.config(),
                            move |d: &[i32], _: &_| emit(d.chunks(channels).map(|f| f.iter().map(|&x| x as f32 / 2147483648.0).sum::<f32>() / channels as f32).collect()),
                            err,
                            None,
                        ),
                        f => return Err(format!("unsupported microphone sample format {f}")),
                    }
                    .map_err(|e| e.to_string())?;
                    stream.play().map_err(|e| e.to_string())?;
                    Ok((stream, name))
                })();
                match r {
                    Ok((stream, name)) => {
                        let _ = ready_tx.send(Ok(name));
                        while !stop2.load(Ordering::Relaxed) {
                            std::thread::sleep(std::time::Duration::from_millis(30));
                        }
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let device = ready_rx.recv().map_err(|_| "microphone thread failed".to_string())??;
        Ok(Self { stop, chunks: rx, device })
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

// ------------------------------------------------------------------ playback

/// Speaker output fed with PCM; `clear` drops queued audio (barge-in).
#[derive(Clone)]
pub struct Player {
    queue: Arc<Mutex<VecDeque<f32>>>,
    rate: u32,
    stop: Arc<AtomicBool>,
    resamplers: Arc<Mutex<Vec<(u32, Resampler)>>>,
}

impl Player {
    #[cfg(not(feature = "devices"))]
    pub fn start() -> Result<Self> {
        Err(NO_DEVICES.into())
    }

    #[cfg(feature = "devices")]
    pub fn start() -> Result<Self> {
        let queue: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32>>();
        let (q, stop2) = (queue.clone(), stop.clone());
        std::thread::Builder::new()
            .name("ql-speaker".into())
            .spawn(move || {
                let r = (|| -> Result<(cpal::Stream, u32)> {
                    let host = cpal::default_host();
                    let dev = host.default_output_device().ok_or("no speaker found")?;
                    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
                    let channels = cfg.channels() as usize;
                    let rate = cfg.sample_rate();
                    let err = |e: cpal::Error| eprintln!("speaker: {e}");
                    let stream = match cfg.sample_format() {
                        cpal::SampleFormat::F32 => {
                            let q = q.clone();
                            dev.build_output_stream(
                                cfg.config(),
                                move |out: &mut [f32], _: &_| {
                                    let mut q = q.lock().unwrap();
                                    for frame in out.chunks_mut(channels) {
                                        let s = q.pop_front().unwrap_or(0.0);
                                        frame.iter_mut().for_each(|x| *x = s);
                                    }
                                },
                                err,
                                None,
                            )
                        }
                        cpal::SampleFormat::I16 => {
                            let q = q.clone();
                            dev.build_output_stream(
                                cfg.config(),
                                move |out: &mut [i16], _: &_| {
                                    let mut q = q.lock().unwrap();
                                    for frame in out.chunks_mut(channels) {
                                        let s = (q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16;
                                        frame.iter_mut().for_each(|x| *x = s);
                                    }
                                },
                                err,
                                None,
                            )
                        }
                        f => return Err(format!("unsupported speaker sample format {f}")),
                    }
                    .map_err(|e| e.to_string())?;
                    stream.play().map_err(|e| e.to_string())?;
                    Ok((stream, rate))
                })();
                match r {
                    Ok((stream, rate)) => {
                        let _ = ready_tx.send(Ok(rate));
                        while !stop2.load(Ordering::Relaxed) {
                            std::thread::sleep(std::time::Duration::from_millis(30));
                        }
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let rate = ready_rx.recv().map_err(|_| "speaker thread failed".to_string())??;
        Ok(Self { queue, rate, stop, resamplers: Default::default() })
    }

    /// Queue 24 kHz mono PCM16 (the speech models' output rate).
    pub fn push(&self, pcm: &[i16]) {
        self.push_at(pcm, SPEAKER_RATE);
    }

    /// Queue mono PCM16 at any sample rate.
    pub fn push_at(&self, pcm: &[i16], rate: u32) {
        let mut out = Vec::with_capacity(pcm.len() * self.rate as usize / rate.max(1) as usize + 8);
        {
            let mut rs = self.resamplers.lock().unwrap();
            if !rs.iter().any(|(r, _)| *r == rate) {
                rs.push((rate, Resampler::new(rate, self.rate)));
            }
            let (_, r) = rs.iter_mut().find(|(r, _)| *r == rate).unwrap();
            r.process(&i16_to_f32(pcm), &mut out);
        }
        self.queue.lock().unwrap().extend(out);
    }

    /// Drop everything queued (user started talking).
    pub fn clear(&self) {
        self.queue.lock().unwrap().clear();
    }

    pub fn is_playing(&self) -> bool {
        !self.queue.lock().unwrap().is_empty()
    }

    /// Seconds of audio still queued.
    pub fn queued_secs(&self) -> f32 {
        self.queue.lock().unwrap().len() as f32 / self.rate as f32
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Decode an MP3/WAV file? Not supported here: TTS uses PCM. Parse a PCM16 WAV body (for tests/tools).
pub fn parse_wav(bytes: &[u8]) -> Option<(Vec<i16>, u32)> {
    if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let rate = u32::from_le_bytes(bytes[24..28].try_into().ok()?);
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let len = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().ok()?) as usize;
        if id == b"data" {
            let end = (i + 8 + len).min(bytes.len());
            return Some((bytes[i + 8..end].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect(), rate));
        }
        i += 8 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_preserves_duration_and_shape() {
        let input: Vec<f32> = (0..48_000).map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0).sin()).collect();
        let mut rs = Resampler::new(48_000, 16_000);
        let mut out = vec![];
        for block in input.chunks(480) {
            rs.process(block, &mut out);
        }
        assert!((out.len() as i64 - 16_000).abs() <= 2, "{}", out.len());
        let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.95 && peak <= 1.0);
    }

    #[test]
    fn wav_roundtrip() {
        let s: Vec<i16> = (0..1000).map(|i| (i * 31 % 2000) as i16 - 1000).collect();
        let (back, rate) = parse_wav(&wav(&s, 16_000)).unwrap();
        assert_eq!((back, rate), (s, 16_000));
    }

    /// Opens the real devices briefly (skips if none).
    #[test]
    fn devices_open() {
        match Player::start() {
            Ok(p) => {
                p.push(&vec![0i16; 2400]);
                std::thread::sleep(std::time::Duration::from_millis(300));
                assert!(!p.is_playing(), "speaker should consume queued audio");
                p.stop();
            }
            Err(e) => eprintln!("no speaker: {e}"),
        }
        match Mic::start() {
            Ok(mut m) => {
                let t = std::time::Instant::now();
                let mut got = 0;
                while t.elapsed() < std::time::Duration::from_secs(2) && got == 0 {
                    while let Ok(c) = m.chunks.try_recv() {
                        got += c.len();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                eprintln!("mic {}: {got} samples", m.device);
                assert!(got > 0, "microphone produced no audio");
            }
            Err(e) => eprintln!("no microphone: {e}"),
        }
    }
}
