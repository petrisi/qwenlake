//! Pinned model specifications and verified downloads from Hugging Face.

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct FileSpec {
    pub path: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Bi-encoder: CLS-pooled, L2-normalized embeddings.
    Embed { dim: usize },
    /// Cross-encoder: encoder + CLS → Dense(GELU) → LayerNorm → Dense(1) head (sentence-transformers modules).
    Rerank,
}

#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    /// Short name used in config (`embed_model = "granite"`).
    pub name: &'static str,
    pub repo: &'static str,
    pub revision: &'static str,
    pub onnx: &'static str,
    pub files: &'static [FileSpec],
    pub kind: Kind,
    pub license: &'static str,
}

/// IBM granite-embedding-english-r2 (149M, Apache-2.0), int8 ONNX conversion by onnx-community.
pub const GRANITE: ModelSpec = ModelSpec {
    name: "granite",
    repo: "onnx-community/granite-embedding-english-r2-ONNX",
    revision: "2a49b9c076aa627b14bc528b36b67462808ccc23",
    onnx: "onnx/model_quantized.onnx",
    files: &[
        FileSpec { path: "onnx/model_quantized.onnx", size: 1_215_232, sha256: "0be6e9b09fb5f56dc4f58120b66d156218a6e26b8c5bc1362ec5676b61d8e5f3" },
        FileSpec { path: "onnx/model_quantized.onnx_data", size: 157_506_560, sha256: "97edcb23cacd7c46a766463c721f761f9360da03206f0676284cff81d7476c7d" },
        FileSpec { path: "tokenizer.json", size: 2_128_614, sha256: "feeb83348dcb033bc6b9d2e1f7906ca9eb2d122845000c9416d894d7c2927149" },
    ],
    kind: Kind::Embed { dim: 768 },
    license: "Apache-2.0",
};

/// Alibaba gte-modernbert-base (149M, Apache-2.0), int8 ONNX from the model repo.
pub const GTE: ModelSpec = ModelSpec {
    name: "gte-modernbert",
    repo: "Alibaba-NLP/gte-modernbert-base",
    revision: "e7f32e3c00f91d699e8c43b53106206bcc72bb22",
    onnx: "onnx/model_int8.onnx",
    files: &[
        FileSpec { path: "onnx/model_int8.onnx", size: 150_218_016, sha256: "bae96b276d342bf86eeee07c1bdbc0c75bb82bf4033941aab7fabc1e33ee3b44" },
        FileSpec { path: "tokenizer.json", size: 3_583_228, sha256: "6c8aaa9a542084f2457eab775d4eeb51f92a70c0fd9de28d5edb0ddec3c08d30" },
    ],
    kind: Kind::Embed { dim: 768 },
    license: "Apache-2.0",
};

const ETTIN_HEAD: [FileSpec; 4] = [
    FileSpec { path: "tokenizer.json", size: 3_583_327, sha256: "28c5e078e4c52aa37cf0e6de1a212878f3dbd58dd1c70466298efe0b6b86db35" },
    FileSpec { path: "2_Dense/model.safetensors", size: 1_048_664, sha256: "ee9b8a9186fffb05cea0cd73e2ccfc8a4bf641c075d8f304e5c4e4f5fe0716d0" },
    FileSpec { path: "3_LayerNorm/model.safetensors", size: 4_248, sha256: "3906f4be69408f4f370c7bfdc2de6ef825d4d1f4da4f01221d831336c0e3a91a" },
    FileSpec { path: "4_Dense/model.safetensors", size: 2_196, sha256: "1a391820f020c8fc3efb1da894e1719cfdfb8a6c73d214f34f5b1802bac8b9dd" },
];

/// cross-encoder/ettin-reranker-68m-v1 (Apache-2.0), int8 ONNX for x86-64 AVX2.
pub const ETTIN_68M_AVX2: ModelSpec = ModelSpec {
    name: "ettin-68m",
    repo: "cross-encoder/ettin-reranker-68m-v1",
    revision: "d166fa88ddde3c42bc3ee92f7df476d941c8204a",
    onnx: "onnx/model_quint8_avx2.onnx",
    files: &[
        FileSpec { path: "onnx/model_quint8_avx2.onnx", size: 69_276_379, sha256: "32972293b8c229a906129aee4feb08fee3df993f9e5ed247179c94bcbbaae06a" },
        ETTIN_HEAD[0],
        ETTIN_HEAD[1],
        ETTIN_HEAD[2],
        ETTIN_HEAD[3],
    ],
    kind: Kind::Rerank,
    license: "Apache-2.0",
};

/// Same reranker, int8 ONNX for ARM64 (and AVX-512).
pub const ETTIN_68M_ARM: ModelSpec = ModelSpec {
    onnx: "onnx/model_qint8_arm64.onnx",
    files: &[
        FileSpec { path: "onnx/model_qint8_arm64.onnx", size: 69_276_379, sha256: "9bb96642058588a4bd85204ff0eadc9b673e2a0efa77ac503838ac97e76f7c8d" },
        ETTIN_HEAD[0],
        ETTIN_HEAD[1],
        ETTIN_HEAD[2],
        ETTIN_HEAD[3],
    ],
    ..ETTIN_68M_AVX2
};

pub fn embedder_by_name(name: &str) -> Option<ModelSpec> {
    [GRANITE, GTE].into_iter().find(|m| m.name == name)
}

pub fn reranker() -> ModelSpec {
    if cfg!(target_arch = "aarch64") { ETTIN_68M_ARM } else { ETTIN_68M_AVX2 }
}

pub fn models_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("QWENLAKE_MODELS_DIR") {
        return PathBuf::from(d);
    }
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("qwenlake").join("models")
}

impl ModelSpec {
    pub fn dir(&self) -> PathBuf {
        models_dir().join(self.repo.replace('/', "__"))
    }
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    /// All files present with the expected size (hashes are checked at download time).
    pub fn is_installed(&self) -> bool {
        let d = self.dir();
        self.files.iter().all(|f| std::fs::metadata(d.join(f.path)).is_ok_and(|m| m.len() == f.size))
    }
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Download any missing files of `spec` (pinned revision, size and SHA-256 verified).
/// `progress(file, done_bytes, total_bytes)` is called during downloads.
pub fn ensure(spec: &ModelSpec, mut progress: impl FnMut(&str, u64, u64)) -> Result<PathBuf, String> {
    let dir = spec.dir();
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("qwenlake/", env!("CARGO_PKG_VERSION")))
        .timeout(None)
        .build()
        .map_err(|e| e.to_string())?;
    for f in spec.files {
        let target = dir.join(f.path);
        if std::fs::metadata(&target).is_ok_and(|m| m.len() == f.size) {
            continue;
        }
        std::fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
        let url = format!("https://huggingface.co/{}/resolve/{}/{}", spec.repo, spec.revision, f.path);
        let mut resp = client.get(&url).send().and_then(|r| r.error_for_status()).map_err(|e| format!("{}: {e}", f.path))?;
        let tmp = target.with_extension("part");
        let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut done = 0u64;
        loop {
            let n = resp.read(&mut buf).map_err(|e| format!("{}: {e}", f.path))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            progress(f.path, done, f.size);
        }
        drop(out);
        let got = hex::encode(h.finalize());
        if got != f.sha256 || done != f.size {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{}: checksum mismatch (got {got}, {done} bytes)", f.path));
        }
        std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    }
    Ok(dir)
}

/// Re-hash installed files (for `qwenlake models verify`-style checks).
pub fn verify(spec: &ModelSpec) -> Vec<String> {
    let d = spec.dir();
    spec.files
        .iter()
        .filter_map(|f| match sha256_file(&d.join(f.path)) {
            Ok(h) if h == f.sha256 => None,
            Ok(h) => Some(format!("{}: sha256 {h} != {}", f.path, f.sha256)),
            Err(e) => Some(format!("{}: {e}", f.path)),
        })
        .collect()
}
