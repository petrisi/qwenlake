mod config;
mod doctor;
mod embedcfg;
mod historycmd;
mod mcpcmd;
mod mediacmd;
mod modelscmd;
mod skillcmd;
mod webcmd;

use clap::{Parser, Subcommand};
use ql_core::{CoreConfig, tools::ShellKind};
use ql_provider::mock::MockProvider;
use ql_provider::models::{self, Registry};
use ql_provider::openai::{OpenAiProvider, TOKEN_PLAN_BASE};
use ql_provider::Provider;
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "qwenlake",
    version = env!("QWENLAKE_VERSION"),
    long_version = concat!(env!("QWENLAKE_VERSION"), "\ntarget:  ", env!("QWENLAKE_TARGET"), "\nprofile: ", env!("QWENLAKE_PROFILE")),
    about = "Interactive agent harness for QwenCloud"
)]
struct Cli {
    /// Model id (default: config `model`, else registry role "main").
    #[arg(long, short, global = true)]
    model: Option<String>,
    /// Reasoning effort (low/high/xhigh/max — only sent if the model supports it).
    #[arg(long, global = true)]
    effort: Option<String>,
    /// Use the offline mock provider instead of QwenCloud.
    #[arg(long)]
    mock: bool,
    /// Do not write a session log file.
    #[arg(long)]
    no_save: bool,
    /// Continue the most recent session started in this directory.
    #[arg(long, short = 'c')]
    r#continue: bool,
    /// Resume a session by id (prefix is enough; see `qwenlake sessions`).
    #[arg(long, short = 'r', value_name = "ID")]
    resume: Option<String>,
    /// Optional agent name stored in the session metadata.
    #[arg(long)]
    name: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// Download the local embedding model (and optionally the reranker), verified by SHA-256.
    Install {
        #[arg(long)]
        reranker: bool,
    },
    /// Show local search models and whether they are installed.
    Status,
    /// Compare the registry with /models and the QwenCloud catalog; --write appends new models to models.toml.
    Refresh {
        /// Probe new chat models (streaming, reasoning, tool calls; ≈4 small requests each).
        #[arg(long)]
        probe: bool,
        /// Append entries for new chat models to ~/.config/qwenlake/models.toml.
        #[arg(long)]
        write: bool,
        /// Catalog section: individual or team.
        #[arg(long, default_value = "individual")]
        plan: String,
    },
    /// Download the published registry snapshot (validated) into registry.toml in the config folder.
    Update {
        #[arg(long)]
        url: Option<String>,
    },
}

#[derive(Subcommand)]
enum Cmd {
    /// Check connectivity; with --probe, test every registry model's capabilities.
    Doctor {
        /// Probe streaming, reasoning, tool calls and effort for each model.
        #[arg(long)]
        probe: bool,
        /// Comma-separated model ids to probe (default: all text models in the registry).
        #[arg(long, value_delimiter = ',')]
        models: Option<Vec<String>>,
    },
    /// List saved sessions (most recent first).
    Sessions {
        /// Only sessions started in the current directory.
        #[arg(long)]
        here: bool,
        /// Also subagents' own session logs (hidden by default).
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Skill library: list, search, show, validate, paths, eject.
    Skill {
        #[command(subcommand)]
        action: skillcmd::SkillCmd,
    },
    /// Past sessions: search, show, digest, reindex.
    History {
        #[command(subcommand)]
        action: historycmd::HistoryCmd,
    },
    /// Learnings (durable facts): add, search, list, verify, rm.
    Learn {
        #[command(subcommand)]
        action: historycmd::LearnCmd,
    },
    /// Use an MCP server for a task: list its tools, call one, disconnect (servers in mcp.json).
    Mcp {
        /// Another mcp.json (default: the one in qwenlake's config folder).
        #[arg(long, global = true)]
        config: Option<std::path::PathBuf>,
        #[command(subcommand)]
        what: mcpcmd::McpCmd,
    },
    /// Web search, page scraping and image search (serper.dev; key in SERPER_API_KEY).
    Web {
        #[command(subcommand)]
        what: webcmd::WebCmd,
    },
    /// Generate images and videos (QwenCloud media models); files go to the artifacts folder.
    Gen {
        #[command(subcommand)]
        what: mediacmd::GenCmd,
    },
    /// Text to speech (qwen-audio-3.0-tts-plus).
    Tts {
        text: Option<String>,
        /// Read the text from a file.
        #[arg(long)]
        file: Option<String>,
        /// longanlingxin (female), longanlufeng (male), or qwen-audio-3.0-tts-plus-<voice>.
        #[arg(long, default_value = "longanlingxin")]
        voice: String,
        /// mp3, wav, pcm, opus
        #[arg(long, default_value = "mp3")]
        format: String,
        /// Speaking rate 0.5-2.0.
        #[arg(long)]
        rate: Option<f32>,
        /// Style instruction, e.g. "calm, warm".
        #[arg(long)]
        instruction: Option<String>,
        /// Output file (default: artifacts folder).
        #[arg(long)]
        out: Option<String>,
    },
    /// Speech to text (qwen-audio-3.0-asr-flash, up to 5 minutes).
    Asr {
        file: String,
        /// Language hint, e.g. en, fi.
        #[arg(long)]
        language: Option<String>,
    },
    /// Retrieval evaluation: measure skill search quality on a query set.
    Eval {
        #[command(subcommand)]
        what: skillcmd::EvalCmd,
    },
    /// Print the effective model registry and roles; `models install` fetches local search models.
    Models {
        #[command(subcommand)]
        action: Option<ModelsCmd>,
    },
    /// Write a sample config file if none exists and print its path.
    Config,
}

struct Settings {
    cfg: config::Config,
}

impl Settings {
    fn provider(&self) -> anyhow::Result<OpenAiProvider> {
        let var = self.cfg.api_key_env.clone().unwrap_or_else(|| "QWENLAKE_API_KEY".into());
        let key = std::env::var(&var).map_err(|_| anyhow::anyhow!("{var} is not set. Export your Token Plan key (sk-sp-…), or run with --mock."))?;
        Ok(OpenAiProvider::new(self.base_url(), key)?)
    }
    fn media(&self) -> anyhow::Result<mediacmd::Media> {
        let var = self.cfg.api_key_env.clone().unwrap_or_else(|| "QWENLAKE_API_KEY".into());
        let key = std::env::var(&var).map_err(|_| anyhow::anyhow!("{var} is not set"))?;
        Ok(mediacmd::Media { client: ql_media::Client::new(&self.base_url(), &key).map_err(|e| anyhow::anyhow!(e))? })
    }

    fn base_url(&self) -> String {
        std::env::var("QWENLAKE_BASE_URL").ok().or_else(|| self.cfg.base_url.clone()).unwrap_or_else(|| TOKEN_PLAN_BASE.to_string())
    }
}

/// Run by a session's command (QWENLAKE_SESSION_VERSION set) but a different version: say so, since
/// session-held MCP servers and approvals may not work (e.g. qwenlake updated while the session runs).
fn session_version_warning() {
    if let Some(msg) = version_mismatch(std::env::var("QWENLAKE_SESSION_VERSION").ok().as_deref(), env!("CARGO_PKG_VERSION")) {
        eprintln!("{msg}");
    }
}

fn version_mismatch(session: Option<&str>, own: &str) -> Option<String> {
    let s = session.filter(|s| !s.is_empty() && *s != own)?;
    Some(format!(
        "qwenlake: warning: this is qwenlake {own}, but the session that runs this command is qwenlake {s}. \
         Session-held MCP servers and approvals may not work: use the session's own qwenlake, or restart the session after an update."
    ))
}

/// Session logs keep everything verbatim (commands, output, anything a command printed), so
/// qwenlake's data and cache folders are kept private to the user on Unix: `0700` on the
/// `qwenlake` folder itself makes everything below it (sessions, artifacts, knowledge, history
/// index) unreachable for other local users, whatever the umask made the files. A missing folder
/// is created 0700; Windows' per-user folders are private already.
fn private_data_dirs() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::fs::DirBuilderExt;
        for base in [dirs::data_local_dir(), dirs::cache_dir()].into_iter().flatten() {
            let d = base.join("qwenlake");
            if !d.exists() {
                // First run: create it private (its parents with the usual mode), so nothing
                // written before the next start is readable by others.
                if let Some(parent) = d.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::DirBuilder::new().mode(0o700).create(&d);
                continue;
            }
            // Only the owner may change the mode: a folder that isn't ours fails quietly.
            if let Ok(m) = std::fs::metadata(&d)
                && m.is_dir()
                && m.permissions().mode() & 0o077 != 0
            {
                let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
}

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let res = rt.block_on(real_main());
    // Dropping the runtime waits for every spawn_blocking task. A blocking task that never ends
    // (e.g. a read on a pipe that stays open) would keep the process alive after the UI closed.
    let t = std::time::Instant::now();
    rt.shutdown_timeout(std::time::Duration::from_secs(1));
    if std::env::var_os("QWENLAKE_DEBUG_SHUTDOWN").is_some() {
        eprintln!("runtime shutdown took {:?}", t.elapsed());
    }
    res
}

async fn real_main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    session_version_warning();
    private_data_dirs();
    let (cfg, overrides) = config::load()?;
    let refs: Vec<&str> = overrides.iter().map(String::as_str).collect();
    models::init(Registry::load(&refs).map_err(|e| anyhow::anyhow!("model registry: {e}"))?);
    let reg = models::registry();
    let hour = chrono::Utc::now().format("%H").to_string().parse().unwrap_or(0);
    let model = cli
        .model
        .clone()
        .or_else(|| cfg.model.clone())
        .or_else(|| reg.role("main", hour).map(String::from))
        .unwrap_or_else(|| "qwen4-max".into());
    let effort = cli.effort.clone().or_else(|| cfg.effort.clone());
    let s = Settings { cfg };

    match cli.cmd {
        Some(Cmd::Doctor { probe, models }) => {
            let p = s.provider()?;
            println!("qwenlake: {}", env!("QWENLAKE_VERSION"));
            println!("system:   {}", ql_core::platform_summary());
            println!("endpoint: {}", s.base_url());
            println!(
                "web:      {}",
                if std::env::var(webcmd::KEY_VAR).is_ok_and(|k| !k.trim().is_empty()) { format!("{} set (qwenlake web …)", webcmd::KEY_VAR) } else { format!("{} not set (web search unavailable)", webcmd::KEY_VAR) }
            );
            if probe {
                doctor::probe(Arc::new(p), models, s.cfg.max_concurrency.unwrap_or(3)).await
            } else {
                println!("model:    {model}");
                doctor::quick(&p, &model).await
            }
        }
        Some(Cmd::Models { action: Some(ModelsCmd::Install { reranker }) }) => {
            let ec = embedcfg::config(&s.cfg).ok_or_else(|| anyhow::anyhow!("embeddings are disabled in config"))?;
            embedcfg::load_embedder(&ec.model, true)?;
            if reranker {
                embedcfg::load_reranker(true)?;
            }
            println!("installed in {}", ql_embed::models::models_dir().display());
            Ok(())
        }
        Some(Cmd::Models { action: Some(ModelsCmd::Refresh { probe, write, plan }) }) => {
            let var = s.cfg.api_key_env.clone().unwrap_or_else(|| "QWENLAKE_API_KEY".into());
            let key = std::env::var(&var).map_err(|_| anyhow::anyhow!("{var} is not set"))?;
            modelscmd::refresh(&s.base_url(), &key, Arc::new(s.provider()?), &plan, probe, write).await
        }
        Some(Cmd::Models { action: Some(ModelsCmd::Update { url }) }) => {
            modelscmd::update(url.as_deref().or(s.cfg.registry_url.as_deref()).unwrap_or(modelscmd::REGISTRY_URL)).await
        }
        Some(Cmd::Models { action: Some(ModelsCmd::Status) }) => {
            for m in [ql_embed::models::GRANITE, ql_embed::models::GTE, ql_embed::models::reranker()] {
                let st = if m.is_installed() { "installed" } else { "not installed" };
                println!("{:<16} {:<14} {:>4} MB  {}  {}@{}", m.name, st, m.total_size() / 1_000_000, m.license, m.repo, &m.revision[..10]);
            }
            Ok(())
        }
        Some(Cmd::Models { action: None }) => {
            println!("registry verified_at {} · night window UTC {:?}", reg.meta.verified_at, reg.meta.night_window_utc.unwrap_or([14, 24]));
            for m in &reg.models {
                println!(
                    "{:<26} vision={:<5} thinking={:<7} night-{:>2}%  {}",
                    m.id,
                    m.vision,
                    format!("{:?}", m.thinking).to_lowercase(),
                    m.night_discount,
                    m.notes
                );
            }
            println!("\nroles:");
            for (r, m) in &reg.roles {
                let fb = reg.fallback_roles.get(r).map(|f| format!(" (fallback {f})")).unwrap_or_default();
                let night = reg.night_roles.get(r).map(|n| format!(" (night {n})")).unwrap_or_default();
                println!("  {r:<11} {m}{fb}{night}");
            }
            Ok(())
        }
        Some(Cmd::Sessions { here, all, limit }) => {
            let Some(dir) = s.cfg.sessions_dir.clone().or_else(ql_core::default_sessions_dir) else { return Ok(()) };
            let cwd = std::env::current_dir()?.display().to_string();
            for x in ql_core::sessions::list(&dir).into_iter().filter(|x| (!here || x.cwd == cwd) && (all || !x.is_subagent())).take(limit) {
                let first: String = x.first_user.chars().take(60).collect();
                let name = x.agent_name.map(|n| format!(" [{n}]")).unwrap_or_default();
                println!("{}  {}  {:>3} msgs  {:<18} {}{}  — {}", &x.id, x.created, x.turns, x.model, x.cwd, name, first);
            }
            Ok(())
        }
        Some(Cmd::Skill { action }) => skillcmd::run(action, &s.cfg),
        Some(Cmd::History { action }) => {
            historycmd::history(action, &s.cfg, || Ok(Arc::new(s.provider()?) as Arc<dyn Provider>)).await
        }
        Some(Cmd::Learn { action }) => historycmd::learn(action, &s.cfg),
        Some(Cmd::Web { what }) => webcmd::run(what).await,
        Some(Cmd::Mcp { config, what }) => {
            let code = mcpcmd::run(what, mcpcmd::Opts { config }).await?;
            if code != 0 {
                use std::io::Write;
                let _ = std::io::stdout().flush();
                std::process::exit(code);
            }
            Ok(())
        }
        Some(Cmd::Gen { what }) => mediacmd::generate(what, &s.media()?).await,
        Some(Cmd::Tts { text, file, voice, format, rate, instruction, out }) => mediacmd::tts(&s.media()?, text, file, voice, format, rate, instruction, out).await,
        Some(Cmd::Asr { file, language }) => mediacmd::asr(&s.media()?, file, language).await,
        Some(Cmd::Eval { what }) => skillcmd::eval(what, &s.cfg),
        Some(Cmd::Config) => {
            match config::ensure_sample() {
                Some(p) => println!("created {}", p.display()),
                None => println!("{}", config::config_dir().map(|d| d.join("config.toml").display().to_string()).unwrap_or_default()),
            }
            Ok(())
        }
        None => {
            let base: Arc<dyn Provider> = if cli.mock { Arc::new(MockProvider::default()) } else { Arc::new(s.provider()?) };
            // One cap on in-flight requests for the agent and all its subagents (Token Plan concurrency).
            let provider: Arc<dyn Provider> = Arc::new(ql_provider::limit::LimitedProvider::new(base, s.cfg.max_concurrency.unwrap_or(3)));
            let mut metadata = std::collections::BTreeMap::new();
            metadata.insert("qwenlake_version".into(), serde_json::json!(env!("QWENLAKE_VERSION")));
            if let Some(n) = cli.name {
                metadata.insert("agent_name".into(), serde_json::json!(n));
            }
            let shell = match s.cfg.shell.as_deref() {
                Some("pwsh") | Some("powershell") => ShellKind::Pwsh,
                Some("bash") => ShellKind::Bash,
                _ => ShellKind::platform_default(),
            };
            let sessions_dir = if cli.no_save { None } else { s.cfg.sessions_dir.clone().or_else(ql_core::default_sessions_dir) };
            let cwd = std::env::current_dir()?;
            let (approvals, approvals_rx) = ql_core::safety::Approvals::new();
            let library = ql_skills::Library::load(ql_skills::builtin::BUILTIN, &config::skill_roots(&s.cfg, &cwd));
            let library_errors: Vec<String> = library.errors.iter().map(|(p, e)| format!("{}: {e}", p.display())).collect();
            let resume = match (&cli.resume, cli.r#continue, &sessions_dir) {
                (Some(id), _, Some(dir)) => Some(ql_core::sessions::find(dir, id).map_err(|e| anyhow::anyhow!(e))?.path),
                (None, true, Some(dir)) => Some(
                    ql_core::sessions::latest_for_cwd(dir, &cwd)
                        .ok_or_else(|| anyhow::anyhow!("no previous session in {}", cwd.display()))?
                        .path,
                ),
                (Some(_), _, None) | (None, true, None) => anyhow::bail!("sessions are not saved (--no-save)"),
                _ => None,
            };
            let cfg = CoreConfig {
                model: model.clone(),
                shell,
                cwd,
                sessions_dir,
                resume,
                effort,
                compact_at: s.cfg.compact_at.unwrap_or(160_000),
                keep_recent_tokens: s.cfg.keep_recent_tokens.unwrap_or(20_000),
                cache_ttl_secs: s.cfg.cache_ttl_secs.unwrap_or(1200),
                parallel_tools: s.cfg.parallel_tools.unwrap_or(true),
                tool_concurrency: s.cfg.tool_concurrency.unwrap_or(3),
                skills: Some(Arc::new(library)),
                skill_hint_min_score: if s.cfg.skill_hints.unwrap_or(true) { Some(s.cfg.skill_hint_min_score.unwrap_or(skillcmd::DEFAULT_HINT_SCORE)) } else { None },
                embeddings: embedcfg::config(&s.cfg),
                subagent: s.cfg.subagents.unwrap_or(true).then(|| ql_core::subagent::SubagentConfig {
                    model: reg.role("subagent", hour).unwrap_or("qwen3.8-flash").to_string(),
                    max_parallel: s.cfg.max_concurrency.unwrap_or(3),
                    max_steps: s.cfg.subagent_max_steps.unwrap_or(40),
                }),
                max_steps: None,
                role_prompt: None,
                shared_embedder: None,
                mcp_pool: None,
                safety: Some(ql_core::safety::SafetyConfig {
                    mode: ql_core::safety::Mode::parse(s.cfg.safety.as_deref().unwrap_or("standard")),
                    allow: s.cfg.safety_allow.clone().unwrap_or_default(),
                    confirm: s.cfg.safety_confirm.clone().unwrap_or_default(),
                }),
                approvals: Some(approvals.clone()),
                memory: if cli.no_save {
                    None
                } else {
                    let paths = historycmd::paths(&s.cfg);
                    Some(ql_core::MemoryConfig {
                        sync: historycmd::sync_enabled(&s.cfg, &paths),
                        paths,
                        digests: s.cfg.digests.unwrap_or(true) && !cli.mock,
                        idle_minutes: s.cfg.digest_idle_minutes.unwrap_or(10),
                        catch_up: s.cfg.digest_catch_up.unwrap_or(3),
                        hint_min_score: if s.cfg.history_hints.unwrap_or(true) { Some(s.cfg.history_hint_min_score.unwrap_or(ql_core::HISTORY_HINT_BM25)) } else { None },
                    })
                },
                metadata,
            };
            let name = provider.name().to_string();
            for e in library_errors {
                eprintln!("skill library: {e}");
            }
            let voice_setup = (!cli.mock && s.cfg.voice.unwrap_or(true)).then(|| {
                let key = std::env::var(s.cfg.api_key_env.clone().unwrap_or_else(|| "QWENLAKE_API_KEY".into())).unwrap_or_default();
                ql_tui::voice::VoiceSetup {
                    base_url: s.base_url(),
                    key,
                    asr_model: reg.role("asr", hour).unwrap_or("qwen-audio-3.0-asr-flash").into(),
                    tts_model: reg.role("tts", hour).unwrap_or("qwen-audio-3.0-tts-plus").into(),
                    tts_voice: s.cfg.tts_voice.clone().unwrap_or_else(|| "longanlingxin".into()),
                    realtime_model: reg.role("realtime", hour).unwrap_or("qwen-audio-3.0-realtime-plus").into(),
                    realtime_voice: s.cfg.realtime_voice.clone().unwrap_or_else(|| "longanqian".into()),
                    language: Some(s.cfg.voice_language.clone().unwrap_or_else(|| "en".into())),
                    full_duplex: s.cfg.voice_full_duplex.unwrap_or(false),
                    turn_detection: s.cfg.voice_turn_detection.clone().unwrap_or_else(|| "server_vad".into()),
                }
            });
            let picker_paths = cfg.sessions_dir.clone().map(|d| {
                let p = historycmd::paths(&s.cfg);
                let sync = historycmd::sync_enabled(&s.cfg, &p);
                ql_tui::MemPaths { sessions: d, knowledge: p.knowledge, sync }
            });
            let (mut cfg, mut approvals_rx) = (cfg, approvals_rx);
            loop {
                let core = ql_core::spawn(provider.clone(), cfg.clone());
                let next = ql_tui::run(core, model.clone(), name.clone(), voice_setup.clone(), Some(approvals_rx), picker_paths.clone()).await?;
                // `/sessions` → Enter: resume the chosen session in a fresh core.
                let Some(path) = next else { return Ok(()) };
                let (a, rx) = ql_core::safety::Approvals::new();
                cfg.approvals = Some(a);
                cfg.resume = Some(path);
                approvals_rx = rx;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::version_mismatch;

    #[test]
    fn warns_only_on_a_different_session_version() {
        assert_eq!(version_mismatch(None, "0.1.6"), None);
        assert_eq!(version_mismatch(Some(""), "0.1.6"), None);
        assert_eq!(version_mismatch(Some("0.1.6"), "0.1.6"), None);
        let m = version_mismatch(Some("0.1.6"), "0.1.7").unwrap();
        assert!(m.contains("qwenlake 0.1.7") && m.contains("qwenlake 0.1.6") && m.contains("MCP"), "{m}");
    }
}
