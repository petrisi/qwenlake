//! `qwenlake skill …` and `qwenlake eval skills`.

use crate::config::{self, Config};
use clap::Subcommand;
use ql_skills::{Layer, Library, builtin::BUILTIN};
use std::path::PathBuf;

/// Minimum BM25 score for turn-start skill hints (tuned with `qwenlake eval skills`).
pub const DEFAULT_HINT_SCORE: f32 = 8.0;

#[derive(Subcommand)]
pub enum SkillCmd {
    /// List all skills with layer and size.
    List,
    /// Search skills like the agent does.
    Search {
        query: Vec<String>,
        #[arg(long, default_value_t = 5)]
        limit: usize,
    },
    /// Print a skill as the agent would receive it.
    Show { name: String },
    /// Validate skill folders against the Agent Skills spec (default: all libraries).
    Validate { paths: Vec<PathBuf> },
    /// Show library locations (lowest precedence first).
    Paths,
    /// Copy a built-in skill into the user library for customization.
    Eject { name: String },
}

#[derive(Subcommand)]
pub enum EvalCmd {
    /// Run a retrieval eval: a library folder and a TOML query set.
    Skills {
        /// Skill library folder to evaluate against.
        #[arg(long)]
        library: PathBuf,
        /// Query set (TOML: [[case]] query = "...", expect = "skill-name" or "" for no match).
        #[arg(long)]
        set: PathBuf,
        /// Print every query with its ranking.
        #[arg(long)]
        verbose: bool,
    },
}

fn library(cfg: &Config) -> anyhow::Result<Library> {
    let cwd = std::env::current_dir()?;
    Ok(Library::load(BUILTIN, &config::skill_roots(cfg, &cwd)))
}

pub fn run(cmd: SkillCmd, cfg: &Config) -> anyhow::Result<()> {
    match cmd {
        SkillCmd::List => {
            let lib = library(cfg)?;
            for s in &lib.skills {
                let d: String = s.description.chars().take(90).collect();
                let warn = if s.problems.is_empty() { "" } else { " ⚠" };
                println!("{:<28} {:<8} {:>6} tok{warn}  {d}", s.name, s.layer.label(), s.tokens());
            }
            for (p, e) in &lib.errors {
                println!("error: {}: {e}", p.display());
            }
            Ok(())
        }
        SkillCmd::Search { query, limit } => {
            let lib = library(cfg)?;
            for (h, s) in lib.search(&query.join(" "), limit) {
                println!("{:>6.2}  {:<28} {}", h.score, s.name, s.description.chars().take(80).collect::<String>());
                if !h.snippet.is_empty() {
                    println!("        § {} — {}", h.section, h.snippet.trim());
                }
            }
            Ok(())
        }
        SkillCmd::Show { name } => {
            let lib = library(cfg)?;
            let s = lib.get(&name).ok_or_else(|| anyhow::anyhow!("no skill named {name}"))?;
            println!("{}", s.render_for_model());
            Ok(())
        }
        SkillCmd::Validate { paths } => {
            let mut bad = 0;
            let dirs: Vec<PathBuf> = if paths.is_empty() {
                let cwd = std::env::current_dir()?;
                config::skill_roots(cfg, &cwd).into_iter().flat_map(|(_, r)| ql_skills::discover(&r)).collect()
            } else {
                paths.iter().flat_map(|p| ql_skills::discover(p)).collect()
            };
            for d in &dirs {
                let r = std::fs::read_to_string(d.join("SKILL.md")).map_err(|e| e.to_string()).and_then(|t| ql_skills::from_text(&t, Layer::User, Some(d.clone())).map_err(|e| e.to_string()));
                match r {
                    Ok(s) if s.problems.is_empty() => println!("ok    {}", d.display()),
                    Ok(s) => {
                        bad += 1;
                        println!("WARN  {}", d.display());
                        for p in s.problems {
                            println!("      - {p}");
                        }
                    }
                    Err(e) => {
                        bad += 1;
                        println!("ERROR {}: {e}", d.display());
                    }
                }
            }
            println!("{} skills checked, {bad} with problems", dirs.len());
            if bad > 0 {
                std::process::exit(1);
            }
            Ok(())
        }
        SkillCmd::Paths => {
            println!("built-in   (in binary): {}", BUILTIN.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "));
            let cwd = std::env::current_dir()?;
            for (l, p) in config::skill_roots(cfg, &cwd) {
                let exists = if p.exists() { "" } else { "  (does not exist)" };
                println!("{:<10} {}{exists}", l.label(), p.display());
            }
            Ok(())
        }
        SkillCmd::Eject { name } => {
            let (_, text) = BUILTIN.iter().find(|(n, _)| *n == name).ok_or_else(|| anyhow::anyhow!("no built-in skill named {name}"))?;
            let cwd = std::env::current_dir()?;
            let root = config::skill_roots(cfg, &cwd).into_iter().find(|(l, _)| *l == Layer::User).map(|(_, p)| p).ok_or_else(|| anyhow::anyhow!("no user library configured"))?;
            let dir = root.join(&name);
            if dir.join("SKILL.md").exists() {
                anyhow::bail!("{} already exists", dir.join("SKILL.md").display());
            }
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("SKILL.md"), text)?;
            println!("{}", dir.join("SKILL.md").display());
            Ok(())
        }
    }
}

#[derive(serde::Deserialize)]
struct EvalSet {
    case: Vec<Case>,
}
#[derive(serde::Deserialize)]
struct Case {
    query: String,
    /// Expected skill; empty = no skill should be suggested.
    #[serde(default)]
    expect: String,
}

pub fn eval(what: EvalCmd) -> anyhow::Result<()> {
    let EvalCmd::Skills { library, set, verbose } = what;
    let lib = Library::load(&[], &[(Layer::User, library)]);
    let cases: EvalSet = toml::from_str(&std::fs::read_to_string(&set)?)?;
    let (mut n, mut hit1, mut hit3, mut rr) = (0usize, 0usize, 0usize, 0f64);
    let mut pos_scores = vec![];
    let mut neg_scores = vec![];
    for c in &cases.case {
        let hits = lib.search(&c.query, 5);
        let top = hits.first().map(|(h, _)| h.score).unwrap_or(0.0);
        if c.expect.is_empty() {
            neg_scores.push(top);
            if verbose {
                println!("  (none)  top={top:>6.2}  {}  → {}", c.query, hits.first().map(|(_, s)| s.name.as_str()).unwrap_or("-"));
            }
            continue;
        }
        n += 1;
        let rank = hits.iter().position(|(_, s)| s.name == c.expect);
        if rank == Some(0) {
            hit1 += 1;
            pos_scores.push(top);
        }
        if rank.is_some_and(|r| r < 3) {
            hit3 += 1;
        }
        if let Some(r) = rank {
            rr += 1.0 / (r as f64 + 1.0);
        }
        if verbose || rank != Some(0) {
            let got: Vec<&str> = hits.iter().take(3).map(|(_, s)| s.name.as_str()).collect();
            println!("{} rank={:<4} {}  → {:?} (want {})", if rank == Some(0) { "  ok" } else { "MISS" }, rank.map(|r| (r + 1).to_string()).unwrap_or("-".into()), c.query, got, c.expect);
        }
    }
    println!("\nlibrary: {} skills · queries: {n} positive, {} negative", lib.skills.len(), neg_scores.len());
    println!("hit@1 {:.1}%  hit@3 {:.1}%  MRR {:.3}", 100.0 * hit1 as f64 / n.max(1) as f64, 100.0 * hit3 as f64 / n.max(1) as f64, rr / n.max(1) as f64);
    // Hint threshold: precision/recall of "top hit is correct and above t" vs negatives above t.
    if !pos_scores.is_empty() {
        println!("\nhint threshold sweep (correct top-1 hits kept / negative queries that would get a hint):");
        for t in [6.0f32, 8.0, 10.0, 12.0, 14.0, 16.0, 18.0, 20.0] {
            let kept = pos_scores.iter().filter(|s| **s >= t).count();
            let fp = neg_scores.iter().filter(|s| **s >= t).count();
            println!("  ≥{t:>4.1}: {kept}/{} correct kept, {fp}/{} negatives hinted", pos_scores.len(), neg_scores.len());
        }
    }
    Ok(())
}
