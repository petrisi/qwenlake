//! `qwenlake history …` and `qwenlake learn …`: cross-session memory for humans and the agent.

use crate::config::Config;
use clap::Subcommand;
use ql_memory::files::{self, LearningMeta, RecordedOn};
use ql_memory::{Memory, Paths, SearchOpts, project, sync};
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum HistoryCmd {
    /// Search past sessions (digests and logs) and learnings.
    Search {
        query: Vec<String>,
        /// Only sessions from the current project.
        #[arg(long)]
        here: bool,
        /// Include the current session (excluded by default when run from inside qwenlake).
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 5)]
        limit: usize,
    },
    /// Show a session's digest (or a condensed log if it has none). Id prefix is enough.
    Show {
        id: String,
        /// Print the condensed transcript instead of the digest.
        #[arg(long)]
        full: bool,
    },
    /// Write digests: for one session id, or every session missing an up-to-date digest.
    Digest {
        id: Option<String>,
        #[arg(long)]
        missing: bool,
        #[arg(long, default_value_t = 10)]
        max: usize,
    },
    /// Rebuild the search index from scratch.
    Reindex,
    /// Show memory locations and counts.
    Paths,
}

#[derive(Subcommand)]
pub enum LearnCmd {
    /// Record a durable fact. Refuses near-duplicates unless --update or --force.
    Add {
        fact: String,
        /// What it is about: hosts, services, tools, projects (comma-separated).
        #[arg(long, value_delimiter = ',', required = true)]
        subject: Vec<String>,
        /// general | host | project (default: host if --host given, else general).
        #[arg(long)]
        scope: Option<String>,
        /// The host this fact is about (for host-scoped facts).
        #[arg(long)]
        host: Option<String>,
        /// Replace an existing learning (id or prefix).
        #[arg(long)]
        update: Option<String>,
        /// Add even if a similar learning exists.
        #[arg(long)]
        force: bool,
    },
    /// Search learnings only.
    Search { query: Vec<String> },
    /// List learnings (optionally only those with a subject).
    List {
        #[arg(long)]
        subject: Option<String>,
    },
    /// Mark a learning as re-verified today.
    Verify { id: String },
    /// List facts proposed from recent session digests, waiting for review.
    Proposed,
    /// Record proposed facts as learnings (keys from `learn proposed`, or --all).
    Accept {
        keys: Vec<String>,
        #[arg(long)]
        all: bool,
    },
    /// Dismiss proposed facts (keys, or --all).
    Reject {
        keys: Vec<String>,
        #[arg(long)]
        all: bool,
    },
    /// Delete a learning.
    Rm { id: String },
}

pub fn paths(cfg: &Config) -> Paths {
    Paths::new(cfg.knowledge_dir.as_deref().map(crate::config::expand_home), cfg.sessions_dir.clone().or_else(ql_core::default_sessions_dir))
}

pub fn sync_enabled(cfg: &Config, p: &Paths) -> bool {
    cfg.knowledge_sync.unwrap_or_else(|| sync::is_repo(&p.knowledge))
}

fn current_project() -> String {
    std::env::var("QWENLAKE_PROJECT").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| project::project_id(&std::env::current_dir().unwrap_or_default()))
}

fn open(p: &Paths) -> anyhow::Result<Memory> {
    Memory::open(p.clone()).map_err(|e| anyhow::anyhow!("history index: {e}"))
}

fn find_session(p: &Paths, prefix: &str) -> anyhow::Result<ql_memory::SessionInfo> {
    let m: Vec<PathBuf> = ql_memory::session_files(&p.sessions)
        .into_iter()
        .filter(|f| f.file_stem().is_some_and(|s| s.to_string_lossy().rsplit('-').next().is_some_and(|id| id.starts_with(prefix))))
        .collect();
    match m.len() {
        0 => anyhow::bail!("no session with id starting \"{prefix}\""),
        1 => ql_memory::read_session(&m[0]).ok_or_else(|| anyhow::anyhow!("cannot read {}", m[0].display())),
        n => anyhow::bail!("\"{prefix}\" matches {n} sessions; use more characters"),
    }
}

pub async fn history(cmd: HistoryCmd, cfg: &Config, provider: impl FnOnce() -> anyhow::Result<std::sync::Arc<dyn ql_provider::Provider>>) -> anyhow::Result<()> {
    let p = paths(cfg);
    match cmd {
        HistoryCmd::Search { query, here, all, limit } => {
            let q = query.join(" ");
            let mut m = open(&p)?;
            let proj = current_project();
            let qvec = crate::embedcfg::installed(cfg).and_then(|e| {
                ql_core::embeddings::attach_memory(&mut m, &e).ok()?;
                ql_core::embeddings::query_vec(&e, &q)
            });
            let opts = SearchOpts {
                project: Some(proj.clone()),
                exclude_session: if all { None } else { std::env::var("QWENLAKE_SESSION_ID").ok() },
                limit: if here { limit * 4 } else { limit },
                qvec,
            };
            let (mut s, l) = m.search(&q, &opts);
            if here {
                s.retain(|h| h.project == proj);
                s.truncate(limit);
            }
            println!("{}", ql_memory::render_results(&q, &s, &l));
        }
        HistoryCmd::Show { id, full } => {
            let info = find_session(&p, &id)?;
            let digest = files::find_digest(&p.knowledge, &info.id);
            println!("session {} · {} · {} · {} turns", info.id, info.started.get(..16).unwrap_or(""), info.project, info.turns);
            match (&digest, full) {
                (Some(d), false) => {
                    println!("# {}\n", d.meta.title);
                    if d.meta.covered < info.turns {
                        println!("(digest covers {} of {} turns; use --full for the rest)\n", d.meta.covered, info.turns);
                    }
                    println!("{}", d.body);
                }
                _ => {
                    if digest.is_none() && !full {
                        println!("(no digest yet; condensed log follows)\n");
                    }
                    println!("{}", ql_memory::render_transcript(&info, if full { 60_000 } else { 20_000 }));
                }
            }
        }
        HistoryCmd::Digest { id, missing, max } => {
            let provider = provider()?;
            let targets: Vec<ql_memory::SessionInfo> = match (id, missing) {
                (Some(id), _) => vec![find_session(&p, &id)?],
                (None, true) => ql_memory::sessions_needing_digest(&p, std::env::var("QWENLAKE_SESSION_ID").ok().as_deref(), std::time::Duration::ZERO, 2)
                    .into_iter()
                    .take(max)
                    .collect(),
                (None, false) => anyhow::bail!("give a session id or --missing"),
            };
            let mut written = vec![];
            for info in targets {
                match ql_core::digest::write(&*provider, &info, &p.knowledge).await {
                    Ok(r) => {
                        println!("{} → {}", info.id, r.title);
                        written.push(r.path);
                    }
                    Err(e) => println!("{}: failed: {e}", info.id),
                }
            }
            if !written.is_empty() && sync_enabled(cfg, &p) {
                let refs: Vec<&std::path::Path> = written.iter().map(|x| x.as_path()).collect();
                let _ = sync::commit_push(&p.knowledge, &refs, &format!("Add {} session digest(s)", written.len()), false);
            }
            if let Ok(mut m) = open(&p) {
                let _ = m.refresh();
            }
        }
        HistoryCmd::Reindex => {
            let _ = std::fs::remove_dir_all(&p.index);
            let t = std::time::Instant::now();
            open(&p)?;
            println!("reindexed in {:.1?}", t.elapsed());
        }
        HistoryCmd::Paths => {
            println!("sessions   {} ({} logs)", p.sessions.display(), ql_memory::session_files(&p.sessions).len());
            println!("knowledge  {} ({} digests, {} learnings){}", p.knowledge.display(), files::digest_files(&p.knowledge).len(), files::learning_files(&p.knowledge).len(), if sync_enabled(cfg, &p) { " [git sync]" } else { "" });
            println!("index      {}", p.index.display());
        }
    }
    Ok(())
}

pub fn learn(cmd: LearnCmd, cfg: &Config) -> anyhow::Result<()> {
    let p = paths(cfg);
    match cmd {
        LearnCmd::Add { fact, subject, scope, host, update, force } => {
            let fact = ql_memory::redact::redact(fact.trim());
            if fact.is_empty() {
                anyhow::bail!("empty fact");
            }
            let subjects: Vec<String> = subject.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let existing = match &update {
                Some(id) => Some(files::find_learning(&p.knowledge, id).ok_or_else(|| anyhow::anyhow!("no learning {id}"))?),
                None => None,
            };
            if existing.is_none() && !force {
                if let Ok(m) = open(&p) {
                    let similar = m.similar_learnings(&fact, &subjects, 6.0);
                    if !similar.is_empty() {
                        println!("Similar learning(s) already exist:");
                        for s in similar.iter().take(3) {
                            println!("- {} ({}): {}", s.id, s.subjects.join(", "), s.fact.replace('\n', " "));
                        }
                        println!("Use --update <id> to replace one, or --force to add a separate learning.");
                        std::process::exit(2);
                    }
                }
            }
            let scope = scope.unwrap_or_else(|| if host.is_some() { "host".into() } else { "general".into() });
            if !["general", "host", "project"].contains(&scope.as_str()) {
                anyhow::bail!("scope must be general, host or project");
            }
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            let meta = LearningMeta {
                id: existing.as_ref().map(|e| e.meta.id.clone()).unwrap_or_else(|| files::new_learning_id(&subjects, &fact)),
                subjects,
                scope: scope.clone(),
                host,
                project: (scope == "project").then(current_project),
                recorded_on: RecordedOn {
                    host: project::hostname(),
                    os: std::env::consts::OS.into(),
                    session: std::env::var("QWENLAKE_SESSION_ID").unwrap_or_default(),
                    at: chrono::Utc::now().to_rfc3339(),
                    model: std::env::var("QWENLAKE_MODEL").unwrap_or_default(),
                    project: current_project(),
                },
                verified_at: today,
            };
            let path = files::write_learning(&p.knowledge, &meta, &fact)?;
            if sync_enabled(cfg, &p) {
                let verb = if existing.is_some() { "Update" } else { "Add" };
                let _ = sync::commit_push(&p.knowledge, &[path.as_path()], &format!("{verb} learning {}", meta.id), false);
            }
            if let Ok(mut m) = open(&p) {
                let _ = m.refresh();
            }
            println!("{} learning {}", if existing.is_some() { "Updated" } else { "Recorded" }, meta.id);
        }
        LearnCmd::Proposed => {
            let props = ql_memory::proposals::pending(&p.knowledge);
            if props.is_empty() {
                println!("No proposed learnings.");
            }
            let mut last = String::new();
            for pr in &props {
                if pr.session != last {
                    println!("\nfrom \"{}\" ({})", pr.digest_title, pr.session);
                    last = pr.session.clone();
                }
                let sim = pr.similar.as_ref().map(|s| format!("  [similar to {s}]")).unwrap_or_default();
                println!("  {}  [{}] {}{sim}", pr.key, pr.subjects.join(", "), pr.fact);
            }
            if !props.is_empty() {
                println!("\nqwenlake learn accept <key>… | --all     qwenlake learn reject <key>… | --all");
            }
        }
        LearnCmd::Accept { keys, all } | LearnCmd::Reject { keys, all } if keys.is_empty() && !all => {
            anyhow::bail!("give proposal keys (see `qwenlake learn proposed`) or --all")
        }
        cmd @ (LearnCmd::Accept { .. } | LearnCmd::Reject { .. }) => {
            let (accepting, keys, all) = match cmd {
                LearnCmd::Accept { keys, all } => (true, keys, all),
                LearnCmd::Reject { keys, all } => (false, keys, all),
                _ => unreachable!(),
            };
            let props = ql_memory::proposals::pending(&p.knowledge);
            let chosen: Vec<String> = props.iter().filter(|pr| all || keys.iter().any(|k| pr.key.starts_with(k.as_str()))).map(|pr| pr.key.clone()).collect();
            if chosen.is_empty() {
                anyhow::bail!("no matching proposals");
            }
            let (a, d) = if accepting { (chosen.clone(), vec![]) } else { (vec![], chosen.clone()) };
            let written = ql_memory::proposals::apply(&p.knowledge, &props, &a, &d)?;
            if sync_enabled(cfg, &p) {
                let refs: Vec<&std::path::Path> = written.iter().map(|p| p.as_path()).collect();
                let _ = sync::commit_push(&p.knowledge, &refs, &format!("Review {} proposed learning(s)", chosen.len()), false);
            }
            if accepting {
                if let Ok(mut m) = open(&p) {
                    let _ = m.refresh();
                }
            }
            println!("{} {} proposal(s)", if accepting { "Accepted" } else { "Dismissed" }, chosen.len());
        }
        LearnCmd::Search { query } => {
            let q = query.join(" ");
            let m = open(&p)?;
            let mut m = m;
            let qvec = crate::embedcfg::installed(cfg).and_then(|e| {
                ql_core::embeddings::attach_memory(&mut m, &e).ok()?;
                ql_core::embeddings::query_vec(&e, &q)
            });
            let (_, l) = m.search(&q, &SearchOpts { project: Some(current_project()), limit: 8, qvec, ..Default::default() });
            println!("{}", ql_memory::render_results(&q, &[], &l));
        }
        LearnCmd::List { subject } => {
            for f in files::learning_files(&p.knowledge) {
                if let Some(l) = files::read_learning(&f) {
                    if subject.as_ref().is_some_and(|s| !l.meta.subjects.iter().any(|x| x.eq_ignore_ascii_case(s))) {
                        continue;
                    }
                    println!("- {} ({}; {}; verified {}): {}", l.meta.id, l.meta.subjects.join(", "), l.meta.scope, l.meta.verified_at, l.fact.replace('\n', " "));
                }
            }
        }
        LearnCmd::Verify { id } => {
            let mut l = files::find_learning(&p.knowledge, &id).ok_or_else(|| anyhow::anyhow!("no learning {id}"))?;
            l.meta.verified_at = chrono::Local::now().format("%Y-%m-%d").to_string();
            let path = files::write_learning(&p.knowledge, &l.meta, &l.fact)?;
            if sync_enabled(cfg, &p) {
                let _ = sync::commit_push(&p.knowledge, &[path.as_path()], &format!("Verify learning {}", l.meta.id), false);
            }
            println!("verified {}", l.meta.id);
        }
        LearnCmd::Rm { id } => {
            let l = files::find_learning(&p.knowledge, &id).ok_or_else(|| anyhow::anyhow!("no learning {id}"))?;
            std::fs::remove_file(&l.path)?;
            if sync_enabled(cfg, &p) {
                let _ = sync::commit_push(&p.knowledge, &[l.path.as_path()], &format!("Remove learning {}", l.meta.id), false);
            }
            if let Ok(mut m) = open(&p) {
                let _ = m.refresh();
            }
            println!("removed {}", l.meta.id);
        }
    }
    Ok(())
}
