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
# cache_ttl_secs = 1200          # assumed prompt-cache lifetime; pending skill unloads apply after longer pauses
# parallel_tools = true          # several `qwenlake gen` calls in one reply run at the same time
# tool_concurrency = 3           # at most this many of them at once (Token Plan media limit)
# skill_dirs = ["~/src/my-skills"]         # user skill libraries (default: <config dir>/skills)
# skill_packs = ["https://github.com/petrisi/qwenlake-skills"]   # git skill packs (`qwenlake skill sync`)
# skill_hints = true             # suggest matching skills to the agent when a turn starts
# skill_hint_min_score = 8.0    # search score needed for a hint
# knowledge_dir = "~/src/qwenlake-knowledge"   # digests + learnings (git repo recommended)
# knowledge_sync = true          # git pull at start, commit + push digests/learnings (default: on if it is a repo)
# digests = true                 # write a digest of each session when it ends
# history_hints = true           # suggest relevant past sessions/learnings on the first message
# history_hint_min_score = 25.0
# embeddings = true              # local semantic search (downloads ~160 MB model on first use)
# embed_model = "granite"        # granite | gte-modernbert
# skill_hint_min_similarity = 0.74
# history_hint_min_similarity = 0.79
# subagents = true               # enable the agent tool (model: registry role "subagent")
# subagent_max_steps = 40        # model calls per subagent before it must report
# voice = true                   # F4 dictation, /speak, /voice realtime mode
# voice_language = "en"          # speech recognition language hint
# tts_voice = "longanlingxin"    # spoken replies (longanlufeng = male)
# realtime_voice = "longanqian"  # voice mode (longanlingxin, longanlingxi, longanxiaoxin, longanlufeng)
# voice_full_duplex = false      # keep the mic open while speaking (use headphones)
# voice_turn_detection = "server_vad"   # or smart_turn_v2
# safety = "standard"            # command safeguard: standard | strict | off
# safety_allow = ["rm -rf /scratch/*"]   # commands (glob) the safeguard always allows
# safety_confirm = ["terraform destroy*", "kubectl delete namespace*"]   # always ask first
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
    pub cache_ttl_secs: Option<u64>,
    pub parallel_tools: Option<bool>,
    pub tool_concurrency: Option<usize>,
    pub skill_dirs: Option<Vec<String>>,
    /// Git URLs of skill packs (`qwenlake skill sync`); default: the qwenlake-skills repo.
    pub skill_packs: Option<Vec<String>>,
    pub skill_hints: Option<bool>,
    pub skill_hint_min_score: Option<f32>,
    pub knowledge_dir: Option<String>,
    pub knowledge_sync: Option<bool>,
    pub digests: Option<bool>,
    /// No effect any more (digests are written only when a session ends); still accepted so
    /// that configs which set them load.
    #[allow(dead_code)]
    pub digest_idle_minutes: Option<u64>,
    #[allow(dead_code)]
    pub digest_catch_up: Option<usize>,
    pub history_hints: Option<bool>,
    pub history_hint_min_score: Option<f32>,
    pub embeddings: Option<bool>,
    pub embed_model: Option<String>,
    pub skill_hint_min_similarity: Option<f32>,
    pub history_hint_min_similarity: Option<f32>,
    /// Where `qwenlake models update` fetches the published registry.
    pub registry_url: Option<String>,
    pub subagents: Option<bool>,
    pub subagent_max_steps: Option<usize>,
    pub voice: Option<bool>,
    pub voice_language: Option<String>,
    pub tts_voice: Option<String>,
    pub realtime_voice: Option<String>,
    pub voice_full_duplex: Option<bool>,
    pub voice_turn_detection: Option<String>,
    pub safety: Option<String>,
    pub safety_allow: Option<Vec<String>>,
    pub safety_confirm: Option<Vec<String>>,
}

pub fn expand_home(p: &str) -> PathBuf {
    match p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
}

pub const DEFAULT_SKILL_PACK: &str = "https://github.com/petrisi/qwenlake-skills";

/// Configured skill packs: (git URL, local folder under `<data dir>/qwenlake/skill-packs`).
pub fn skill_packs(cfg: &Config) -> Vec<(String, PathBuf)> {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("qwenlake").join("skill-packs");
    cfg.skill_packs
        .clone()
        .unwrap_or_else(|| vec![DEFAULT_SKILL_PACK.to_string()])
        .into_iter()
        .map(|url| {
            let name = url.trim_end_matches('/').trim_end_matches(".git").rsplit(['/', ':']).next().unwrap_or("pack").to_string();
            (url, base.join(name))
        })
        .collect()
}

/// Skill library roots, lowest precedence first: synced packs, user libraries, the project's
/// `.qwenlake/skills`.
pub fn skill_roots(cfg: &Config, cwd: &std::path::Path) -> Vec<(ql_skills::Layer, PathBuf)> {
    let mut roots = vec![];
    for (_, dir) in skill_packs(cfg) {
        if dir.is_dir() {
            roots.push((ql_skills::Layer::Pack, dir));
        }
    }
    let user: Vec<PathBuf> = match &cfg.skill_dirs {
        Some(v) => v.iter().map(|d| expand_home(d)).collect(),
        None => config_dir().map(|d| d.join("skills")).into_iter().collect(),
    };
    for u in user {
        roots.push((ql_skills::Layer::User, u));
    }
    roots.push((ql_skills::Layer::Project, cwd.join(".qwenlake").join("skills")));
    roots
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
    // Layers: built-in snapshot < downloaded snapshot (`models update`, if newer) < user models.toml.
    let builtin_date = toml::from_str::<toml::Table>(ql_provider::models::BUILTIN).ok().and_then(|t| t.get("meta")?.get("verified_at")?.as_str().map(String::from)).unwrap_or_default();
    let downloaded = std::fs::read_to_string(dir.join("registry.toml")).ok().filter(|s| {
        toml::from_str::<toml::Table>(s).ok().and_then(|t| t.get("meta")?.get("verified_at")?.as_str().map(|d| d > builtin_date.as_str())).unwrap_or(false)
    });
    let overrides = downloaded.into_iter().chain(std::fs::read_to_string(dir.join("models.toml")).ok()).collect();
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
