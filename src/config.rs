//! User configuration: ~/.config/qwenlake/config.toml (+ models.toml registry overrides).

use serde::Deserialize;
use std::path::PathBuf;

pub const SAMPLE: &str = r#"# qwenlake configuration
# model = "qwen4-max"            # default: registry role "main"
# effort = "high"                # reasoning effort, sent only if the model supports it
# base_url = "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1"
# api_key_env = "QWENLAKE_API_KEY"
# shell = "bash"                 # bash | pwsh (default: bash on Linux, pwsh on Windows)
# sessions_dir = "/path/to/sessions"
# max_concurrency = 3            # in-flight model requests (Token Plan Standard: 3-4)
# compact_at = 160000            # auto-compact at this many context tokens (capped at 75% of the model window)
# keep_recent_tokens = 20000     # recent context kept verbatim after compaction
"#;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    pub shell: Option<String>,
    pub sessions_dir: Option<PathBuf>,
    pub max_concurrency: Option<usize>,
    pub compact_at: Option<u64>,
    pub keep_recent_tokens: Option<u64>,
}

pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("qwenlake"))
}

pub fn load() -> anyhow::Result<(Config, Vec<String>)> {
    let Some(dir) = config_dir() else { return Ok((Config::default(), vec![])) };
    let cfg_path = dir.join("config.toml");
    let cfg = match std::fs::read_to_string(&cfg_path) {
        Ok(s) => toml::from_str(&s).map_err(|e| anyhow::anyhow!("{}: {e}", cfg_path.display()))?,
        Err(_) => Config::default(),
    };
    let overrides = std::fs::read_to_string(dir.join("models.toml")).ok().into_iter().collect();
    Ok((cfg, overrides))
}

/// Write a commented sample config if none exists. Returns the path when created.
pub fn ensure_sample() -> Option<PathBuf> {
    let dir = config_dir()?;
    let p = dir.join("config.toml");
    if p.exists() {
        return None;
    }
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(&p, SAMPLE).ok()?;
    Some(p)
}
