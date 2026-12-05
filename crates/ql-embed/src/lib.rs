//! Local embeddings and reranking on CPU (ONNX Runtime via `ort`), plus a content-hash cache.
//!
//! Models are downloaded on first use from pinned Hugging Face revisions and verified by SHA-256.

pub mod cache;
pub mod models;

use models::{Kind, ModelSpec};
use ort::session::Session;
use ort::value::Tensor;
use std::sync::{Mutex, OnceLock};
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams, TruncationStrategy};

pub type Result<T> = std::result::Result<T, String>;

fn env() -> Result<&'static ort::environment::Environment> {
    static ENV: OnceLock<std::result::Result<ort::environment::Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| ort::init().with_name("qwenlake").build().map_err(|e| e.to_string())).as_ref().map_err(|e| e.clone())
}

fn threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 4)
}

fn session(spec: &ModelSpec) -> Result<Session> {
    let path = spec.dir().join(spec.onnx);
    Session::builder(env()?)
        .map_err(|e| e.to_string())?
        .with_intra_threads(threads())
        .map_err(|e| e.to_string())?
        .commit_from_file(&path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn tokenizer(spec: &ModelSpec, max_len: usize, pair: bool) -> Result<Tokenizer> {
    let mut t = Tokenizer::from_file(spec.dir().join("tokenizer.json")).map_err(|e| e.to_string())?;
    let pad_token = ["[PAD]", "<pad>"].iter().find(|p| t.token_to_id(p).is_some()).copied().unwrap_or("[PAD]");
    let pad_id = t.token_to_id(pad_token).unwrap_or(0);
    t.with_padding(Some(PaddingParams { strategy: PaddingStrategy::BatchLongest, pad_id, pad_token: pad_token.into(), ..Default::default() }));
    t.with_truncation(Some(TruncationParams {
        max_length: max_len,
        strategy: if pair { TruncationStrategy::OnlySecond } else { TruncationStrategy::LongestFirst },
        ..Default::default()
    }))
    .map_err(|e| e.to_string())?;
    Ok(t)
}

/// Run the encoder on a batch; returns (batch, seq, hidden) data + dims of `last_hidden_state`
/// (or of `sentence_embedding` as (batch, 1, hidden) when the model exports it).
fn encode(s: &Mutex<Session>, encs: &[tokenizers::Encoding]) -> Result<(Vec<f32>, usize, usize, usize)> {
    let b = encs.len();
    let n = encs.iter().map(|e| e.get_ids().len()).max().unwrap_or(0);
    let mut ids = Vec::with_capacity(b * n);
    let mut mask = Vec::with_capacity(b * n);
    for e in encs {
        ids.extend(e.get_ids().iter().map(|&x| x as i64));
        mask.extend(e.get_attention_mask().iter().map(|&x| x as i64));
    }
    let mut s = s.lock().map_err(|_| "session poisoned".to_string())?;
    let pooled = s.outputs().iter().any(|o| o.name() == "sentence_embedding");
    let out = s
        .run(ort::inputs![
            "input_ids" => Tensor::from_array(([b, n], ids)).map_err(|e| e.to_string())?,
            "attention_mask" => Tensor::from_array(([b, n], mask)).map_err(|e| e.to_string())?,
        ])
        .map_err(|e| e.to_string())?;
    let name = if pooled { "sentence_embedding" } else { "last_hidden_state" };
    let (shape, data) = out[name].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    let dims: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
    Ok(match dims.as_slice() {
        [b, h] => (data.to_vec(), *b, 1, *h),
        [b, n, h] => (data.to_vec(), *b, *n, *h),
        _ => return Err(format!("unexpected output shape {dims:?}")),
    })
}

fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.iter_mut().for_each(|x| *x /= n);
}

// ------------------------------------------------------------------ embedder

pub struct Embedder {
    pub spec: ModelSpec,
    session: Mutex<Session>,
    tok: Tokenizer,
    pub dim: usize,
}

impl Embedder {
    /// Load an installed model (see `models::ensure`). `max_len` caps tokens per text.
    pub fn load(spec: ModelSpec, max_len: usize) -> Result<Self> {
        let Kind::Embed { dim } = spec.kind else { return Err(format!("{} is not an embedding model", spec.name)) };
        Ok(Self { spec, session: Mutex::new(session(&spec)?), tok: tokenizer(&spec, max_len, false)?, dim })
    }

    /// Embed texts (CLS pooling, L2-normalized), in batches of 8.
    pub fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(8) {
            let encs = self.tok.encode_batch(chunk.to_vec(), true).map_err(|e| e.to_string())?;
            let (data, b, n, h) = encode(&self.session, &encs)?;
            for i in 0..b {
                let start = i * n * h; // CLS = first token (or the pooled vector when n == 1)
                let mut v = data[start..start + h].to_vec();
                normalize(&mut v);
                out.push(v);
            }
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------ reranker

struct Head {
    w1: Vec<f32>, // [h, h] (out, in)
    ln_w: Vec<f32>,
    ln_b: Vec<f32>,
    w2: Vec<f32>, // [h]
    b2: f32,
    h: usize,
}

fn load_tensors(path: &std::path::Path) -> Result<Vec<(String, Vec<usize>, Vec<f32>)>> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let st = safetensors::SafeTensors::deserialize(&bytes).map_err(|e| e.to_string())?;
    Ok(st
        .tensors()
        .into_iter()
        .map(|(name, v)| {
            let data = v.data().chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            (name, v.shape().to_vec(), data)
        })
        .collect())
}

impl Head {
    fn load(spec: &ModelSpec) -> Result<Self> {
        let d = spec.dir();
        let dense1 = load_tensors(&d.join("2_Dense/model.safetensors"))?;
        let ln = load_tensors(&d.join("3_LayerNorm/model.safetensors"))?;
        let dense2 = load_tensors(&d.join("4_Dense/model.safetensors"))?;
        let w1 = dense1.iter().find(|t| t.1.len() == 2).ok_or("2_Dense: no weight")?;
        let h = w1.1[1];
        let ln_w = ln.iter().find(|t| t.0.ends_with("weight")).ok_or("3_LayerNorm: no weight")?.2.clone();
        let ln_b = ln.iter().find(|t| t.0.ends_with("bias")).ok_or("3_LayerNorm: no bias")?.2.clone();
        let w2 = dense2.iter().find(|t| t.0.ends_with("weight")).ok_or("4_Dense: no weight")?.2.clone();
        let b2 = dense2.iter().find(|t| t.0.ends_with("bias")).map(|t| t.2[0]).unwrap_or(0.0);
        Ok(Head { w1: w1.2.clone(), ln_w, ln_b, w2, b2, h })
    }

    fn score(&self, cls: &[f32]) -> f32 {
        let h = self.h;
        // Dense (no bias) + exact GELU
        let mut x: Vec<f32> = (0..h).map(|o| self.w1[o * h..(o + 1) * h].iter().zip(cls).map(|(w, v)| w * v).sum::<f32>()).map(gelu).collect();
        // LayerNorm (eps 1e-5)
        let mean = x.iter().sum::<f32>() / h as f32;
        let var = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / h as f32;
        let inv = 1.0 / (var + 1e-5).sqrt();
        for (i, v) in x.iter_mut().enumerate() {
            *v = (*v - mean) * inv * self.ln_w[i] + self.ln_b[i];
        }
        // Dense → 1
        x.iter().zip(&self.w2).map(|(a, b)| a * b).sum::<f32>() + self.b2
    }
}

/// erf via Abramowitz–Stegun 7.1.26 (|error| < 1.5e-7).
fn erf(x: f32) -> f32 {
    let s = x.signum();
    let x = x.abs() as f64;
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    s * y as f32
}

fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + erf(x / std::f32::consts::SQRT_2))
}

pub struct Reranker {
    pub spec: ModelSpec,
    session: Mutex<Session>,
    tok: Tokenizer,
    head: Head,
}

impl Reranker {
    pub fn load(spec: ModelSpec, max_len: usize) -> Result<Self> {
        if spec.kind != Kind::Rerank {
            return Err(format!("{} is not a reranker", spec.name));
        }
        Ok(Self { spec, session: Mutex::new(session(&spec)?), tok: tokenizer(&spec, max_len, true)?, head: Head::load(&spec)? })
    }

    /// Relevance logits of each doc for the query (higher = more relevant).
    pub fn score(&self, query: &str, docs: &[&str]) -> Result<Vec<f32>> {
        let mut out = Vec::with_capacity(docs.len());
        for chunk in docs.chunks(8) {
            let pairs: Vec<(String, String)> = chunk.iter().map(|d| (query.to_string(), d.to_string())).collect();
            let encs = self.tok.encode_batch(pairs, true).map_err(|e| e.to_string())?;
            let (data, b, n, h) = encode(&self.session, &encs)?;
            for i in 0..b {
                let start = i * n * h;
                out.push(self.head.score(&data[start..start + h]));
            }
        }
        Ok(out)
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gelu_matches_reference() {
        // torch.nn.functional.gelu reference values
        for (x, want) in [(-2.0f32, -0.04550027), (-0.5, -0.15426877), (0.0, 0.0), (1.0, 0.84134475), (3.0, 2.9959502)] {
            assert!((gelu(x) - want).abs() < 1e-5, "gelu({x}) = {}", gelu(x));
        }
    }

    /// Needs the models installed (`qwenlake models install`); skipped otherwise.
    #[test]
    fn models_rank_relevant_text_higher() {
        let (e, r) = (models::GRANITE, models::reranker());
        if !e.is_installed() || !r.is_installed() {
            eprintln!("models not installed; skipping");
            return;
        }
        let emb = Embedder::load(e, 256).unwrap();
        let v = emb.embed(&["fix stale NFS file handle", "Remount the NFS share after the export changed", "bake sourdough bread"]).unwrap();
        assert!(cosine(&v[0], &v[1]) > cosine(&v[0], &v[2]) + 0.1, "{} vs {}", cosine(&v[0], &v[1]), cosine(&v[0], &v[2]));
        let rr = Reranker::load(r, 256).unwrap();
        let s = rr.score("how do I fix a stale nfs file handle", &["Remount the NFS share: umount -l /mnt && mount /mnt", "Knead the dough for ten minutes"]).unwrap();
        assert!(s[0] > s[1] + 2.0, "{s:?}");
    }
}

/// Embed texts, reusing (and extending) the on-disk cache for this model.
pub fn embed_cached(emb: &Embedder, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
    let mut cache = cache::EmbeddingCache::open(emb.spec.name, emb.dim);
    let keys: Vec<u64> = texts.iter().map(|t| cache::key(emb.spec.name, t)).collect();
    let missing: Vec<usize> = (0..texts.len()).filter(|&i| cache.get(keys[i]).is_none()).collect();
    for batch in missing.chunks(32) {
        let b: Vec<&str> = batch.iter().map(|&i| texts[i]).collect();
        for (&i, v) in batch.iter().zip(emb.embed(&b)?) {
            cache.insert(keys[i], v);
        }
        let _ = cache.flush(); // keep progress if interrupted
    }
    Ok(keys.iter().map(|k| cache.get(*k).cloned().unwrap_or_default()).collect())
}
