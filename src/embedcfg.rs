//! CLI-side embedding helpers (progress output; models install/status).

use ql_core::embeddings::{self, EmbedConfig};
use ql_embed::{Embedder, Reranker, models};
use std::sync::Arc;

pub fn config(cfg: &crate::config::Config) -> Option<EmbedConfig> {
    if !cfg.embeddings.unwrap_or(true) {
        return None;
    }
    Some(EmbedConfig {
        model: cfg.embed_model.clone().unwrap_or_else(|| "granite".into()),
        download: true,
        skill_hint_similarity: cfg.skill_hint_min_similarity.unwrap_or(0.74),
        history_hint_similarity: cfg.history_hint_min_similarity.unwrap_or(ql_core::HISTORY_HINT_SIMILARITY),
    })
}

/// Load the configured embedder if it is installed (never downloads; CLI stays fast).
pub fn installed(cfg: &crate::config::Config) -> Option<Arc<Embedder>> {
    let mut c = config(cfg)?;
    c.download = false;
    embeddings::load(&c, |_| {}).ok()
}

pub fn load_embedder(name: &str, download: bool) -> anyhow::Result<Embedder> {
    let spec = models::embedder_by_name(name).ok_or_else(|| anyhow::anyhow!("unknown embedder {name} (granite, gte-modernbert)"))?;
    install(&spec, download)?;
    Embedder::load(spec, 256).map_err(|e| anyhow::anyhow!(e))
}

pub fn load_reranker(download: bool) -> anyhow::Result<Reranker> {
    let spec = models::reranker();
    install(&spec, download)?;
    Reranker::load(spec, 256).map_err(|e| anyhow::anyhow!(e))
}

pub fn install(spec: &models::ModelSpec, download: bool) -> anyhow::Result<()> {
    if spec.is_installed() {
        return Ok(());
    }
    if !download {
        anyhow::bail!("model {} not installed (run `qwenlake models install`)", spec.name);
    }
    eprintln!("downloading {} ({} MB, {})…", spec.repo, spec.total_size() / 1_000_000, spec.license);
    let mut last = 0u64;
    models::ensure(spec, |f, done, total| {
        let pct = done * 100 / total.max(1);
        if pct >= last + 10 || done == total {
            eprintln!("  {f}: {pct}%");
            last = if done == total { 0 } else { pct };
        }
    })
    .map_err(|e| anyhow::anyhow!(e))?;
    Ok(())
}

pub fn vectors(emb: &Embedder, chunks: &[(String, String)]) -> anyhow::Result<ql_search::hybrid::VectorIndex> {
    let texts: Vec<&str> = chunks.iter().map(|(_, t)| t.as_str()).collect();
    let vecs = ql_embed::embed_cached(emb, &texts).map_err(|e| anyhow::anyhow!(e))?;
    let mut vi = ql_search::hybrid::VectorIndex::new(emb.dim);
    for ((p, t), v) in chunks.iter().zip(vecs) {
        vi.push(p, t, &v);
    }
    Ok(vi)
}
