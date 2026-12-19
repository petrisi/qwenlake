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
        /// The fact, or `-` to read it from standard input (a shell changes `$`, backticks and
        /// quotes inside "…").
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

/// Commit to the knowledge repository (pushed when a session ends). The change itself is saved
/// already, so a failure is only a warning.
fn commit(knowledge: &std::path::Path, paths: &[&std::path::Path], message: &str) {
    if let Err(e) = sync::commit_push(knowledge, paths, message, false) {
        eprintln!("warning: saved, but not committed in {}: {e}", knowledge.display());
    }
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
                        println!("{} → {}{}", info.id, r.title, ql_core::digest::tokens_label(&r.spent));
                        written.push(r.path);
                    }
                    Err(e) => println!("{}: failed{}: {e}", info.id, ql_core::digest::tokens_label(&e.spent)),
                }
            }
            if !written.is_empty() && sync_enabled(cfg, &p) {
                let refs: Vec<&std::path::Path> = written.iter().map(|x| x.as_path()).collect();
                commit(&p.knowledge, &refs, &format!("Add {} session digest(s)", written.len()));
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

/// The fact given on the command line, or all of `input` for `-`.
fn fact_text(arg: String, input: &mut dyn std::io::Read) -> anyhow::Result<String> {
    if arg != "-" {
        return Ok(arg);
    }
    let mut s = String::new();
    input.read_to_string(&mut s)?;
    Ok(s.trim_start_matches('\u{feff}').to_string())
}

pub fn learn(cmd: LearnCmd, cfg: &Config) -> anyhow::Result<()> {
    let p = paths(cfg);
    match cmd {
        LearnCmd::Add { fact, subject, scope, host, update, force } => {
            let fact = fact_text(fact, &mut std::io::stdin())?;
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
                let known: Vec<files::Learning> = files::learning_files(&p.knowledge).iter().filter_map(|f| files::read_learning(f)).collect();
                let facts: Vec<String> = known.iter().map(|l| l.fact.clone()).collect();
                // Meaning (embeddings) when the model is installed, else word overlap.
                let vectors = crate::embedcfg::installed(cfg).and_then(|e| {
                    let texts: Vec<String> = std::iter::once(&fact).chain(facts.iter()).map(|t| ql_memory::dedup::clean(t)).collect();
                    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
                    ql_embed::embed_cached(&e, &refs).ok()
                });
                let similar = ql_memory::dedup::find_similar(&fact, &facts, vectors.as_ref().map(|v| (v[0].as_slice(), &v[1..])));
                {
                    if !similar.is_empty() {
                        println!("Similar learning(s) already exist:");
                        for (i, score) in similar.iter().take(3) {
                            let l = &known[*i];
                            println!("- {} ({}; similarity {score:.2}): {}", l.meta.id, l.meta.subjects.join(", "), l.fact.replace('\n', " "));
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
                commit(&p.knowledge, &[path.as_path()], &format!("{verb} learning {}", meta.id));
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
                commit(&p.knowledge, &refs, &format!("Review {} proposed learning(s)", chosen.len()));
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
                commit(&p.knowledge, &[path.as_path()], &format!("Verify learning {}", l.meta.id));
            }
            println!("verified {}", l.meta.id);
        }
        LearnCmd::Rm { id } => {
            let l = files::find_learning(&p.knowledge, &id).ok_or_else(|| anyhow::anyhow!("no learning {id}"))?;
            std::fs::remove_file(&l.path)?;
            if sync_enabled(cfg, &p) {
                commit(&p.knowledge, &[l.path.as_path()], &format!("Remove learning {}", l.meta.id));
            }
            if let Ok(mut m) = open(&p) {
                let _ = m.refresh();
            }
            println!("removed {}", l.meta.id);
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct HistCase {
    query: String,
    /// Session or learning ids that are a useful hint; empty = nothing should be hinted.
    #[serde(default)]
    expect: Vec<String>,
}

#[derive(serde::Deserialize)]
struct HistSet {
    case: Vec<HistCase>,
}

/// `qwenlake eval history`: ranking quality and hint-threshold sweep on a synthetic corpus.
/// Uses a temporary index; never touches the real history.
mod embedded {
    include!(concat!(env!("OUT_DIR"), "/history_eval.rs"));
}

pub fn eval(corpus: Option<PathBuf>, set: Option<PathBuf>, bm25: bool, verbose: bool, cfg: &Config) -> anyhow::Result<()> {
    let tmp = std::env::temp_dir().join(format!("ql-histeval-{}", std::process::id()));
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(tmp.clone());
    // Built-in corpus and queries are unpacked into the temp folder unless paths are given.
    if corpus.is_none() || set.is_none() {
        for (rel, text) in embedded::HISTORY_EVAL {
            let p = tmp.join("builtin").join(rel);
            std::fs::create_dir_all(p.parent().unwrap())?;
            std::fs::write(&p, text)?;
        }
    }
    let corpus = corpus.unwrap_or_else(|| tmp.join("builtin/knowledge"));
    let set = set.unwrap_or_else(|| tmp.join("builtin/queries.toml"));
    let (corpus, set) = (corpus.as_path(), set.as_path());
    if !corpus.is_dir() {
        anyhow::bail!("corpus folder not found: {}", corpus.display());
    }
    let text = std::fs::read_to_string(set).map_err(|e| anyhow::anyhow!("{}: {e}", set.display()))?;
    let cases: HistSet = toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", set.display()))?;
    let paths = Paths { knowledge: corpus.to_path_buf(), sessions: tmp.join("sessions"), index: tmp.join("index") };
    let mut m = open(&paths)?;
    let emb = if bm25 { None } else { crate::embedcfg::installed(cfg) };
    if let Some(e) = &emb {
        let n = ql_core::embeddings::attach_memory(&mut m, e).map_err(|e| anyhow::anyhow!(e))?;
        println!("dense + BM25 ({n} chunks embedded)");
    } else {
        println!("BM25 only");
    }
    // For each query: the hint candidates (top 3 sessions + top 3 learnings) with their score.
    struct Res {
        expect: Vec<String>,
        cands: Vec<(String, f32, f32)>, // id, bm25 score, cosine
        rank: Option<usize>,
    }
    let mut res = vec![];
    for c in &cases.case {
        let qvec = emb.as_ref().and_then(|e| ql_core::embeddings::query_vec(e, &c.query));
        let (s, l) = m.search(&c.query, &SearchOpts { limit: 3, qvec, ..Default::default() });
        let mut cands: Vec<(String, f32, f32)> = s.iter().map(|h| (h.id.clone(), h.score, h.similarity.unwrap_or(0.0))).collect();
        cands.extend(l.iter().take(3).map(|h| (h.id.clone(), h.score, h.similarity.unwrap_or(0.0))));
        let ranked: Vec<&String> = s.iter().map(|h| &h.id).chain(l.iter().map(|h| &h.id)).collect();
        let rank = if c.expect.is_empty() { None } else { s.iter().position(|h| c.expect.contains(&h.id)).or_else(|| l.iter().position(|h| c.expect.contains(&h.id))) };
        if verbose || (!c.expect.is_empty() && rank != Some(0)) {
            let top: Vec<String> = cands.iter().map(|(id, sc, cs)| format!("{id}({sc:.1}/{cs:.2})")).collect();
            let tag = if c.expect.is_empty() { "none" } else if rank == Some(0) { "  ok" } else { "MISS" };
            println!("{tag} {}  → {}  want {:?}", c.query, top.join(" "), c.expect);
        }
        let _ = ranked;
        res.push(Res { expect: c.expect.clone(), cands, rank });
    }
    let pos: Vec<&Res> = res.iter().filter(|r| !r.expect.is_empty()).collect();
    let neg: Vec<&Res> = res.iter().filter(|r| r.expect.is_empty()).collect();
    let pct = |a: usize, b: usize| 100.0 * a as f64 / b.max(1) as f64;
    let h1 = pos.iter().filter(|r| r.rank == Some(0)).count();
    let h3 = pos.iter().filter(|r| r.rank.is_some_and(|x| x < 3)).count();
    println!("\ncorpus: {} digests, {} learnings · queries: {} positive, {} negative", files::digest_files(corpus).len(), files::learning_files(corpus).len(), pos.len(), neg.len());
    println!("top-1 (session or learning list) {:.1}%   in top-3 {:.1}%", pct(h1, pos.len()), pct(h3, pos.len()));
    // A hint is shown when some candidate passes the threshold; it is useful if an expected item passes.
    let sweep = |dense: bool, ts: &[f32]| {
        println!("\nhint threshold on {} (useful hints on positives / any hint on negatives / noise items per hint):", if dense { "cosine similarity" } else { "BM25 score" });
        for &t in ts {
            let pass = |c: &(String, f32, f32)| if dense { c.2 >= t } else { c.1 >= t };
            let useful = pos.iter().filter(|r| r.cands.iter().any(|c| pass(c) && r.expect.contains(&c.0))).count();
            let fp = neg.iter().filter(|r| r.cands.iter().any(pass)).count();
            let (mut shown, mut noise) = (0, 0);
            for r in &res {
                let n: Vec<_> = r.cands.iter().filter(|c| pass(c)).collect();
                if !n.is_empty() {
                    shown += 1;
                    noise += n.iter().filter(|c| !r.expect.contains(&c.0)).count();
                }
            }
            println!("  ≥{t:<5}: useful {useful}/{} ({:.0}%) · negatives hinted {fp}/{} · noise/hint {:.1}", pos.len(), pct(useful, pos.len()), neg.len(), noise as f64 / shown.max(1) as f64);
        }
    };
    if emb.is_some() {
        sweep(true, &[0.65, 0.68, 0.70, 0.72, 0.74, 0.75, 0.76, 0.78, 0.80, 0.82]);
        // Gate + margin: hint only if the best item reaches the gate; include items within the margin of it.
        println!("\ngate on best cosine + margin (useful / negatives hinted / noise items per hint):");
        for gate in [0.76f32, 0.77, 0.78, 0.79, 0.80] {
            let mut row = format!("  gate {gate:.2}:");
            for margin in [0.02f32, 0.03, 0.05] {
                let (mut useful, mut fp, mut shown, mut noise) = (0, 0, 0, 0);
                for r in &res {
                    let best = r.cands.iter().map(|c| c.2).fold(0.0f32, f32::max);
                    if best < gate {
                        continue;
                    }
                    let inc: Vec<_> = r.cands.iter().filter(|c| c.2 >= best - margin).collect();
                    shown += 1;
                    noise += inc.iter().filter(|c| !r.expect.contains(&c.0)).count();
                    if r.expect.is_empty() {
                        fp += 1;
                    } else if inc.iter().any(|c| r.expect.contains(&c.0)) {
                        useful += 1;
                    }
                }
                row += &format!("  m{margin:.2} {useful}/{} · {fp}/{} · {:.1}", pos.len(), neg.len(), noise as f64 / shown.max(1) as f64);
            }
            println!("{row}");
        }
    } else {
        sweep(false, &[10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 50.0]);
    }
    let _ = std::fs::remove_dir_all(tmp);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn fact_from_the_argument_or_stdin() {
        let text = "Kit is $29.99, run `x`, say \"hi\" € ₄";
        assert_eq!(super::fact_text("-".into(), &mut format!("\u{feff}{text}").as_bytes()).unwrap(), text);
        assert_eq!(super::fact_text("plain - fact".into(), &mut "ignored".as_bytes()).unwrap(), "plain - fact");
    }
}
