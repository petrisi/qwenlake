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
    /// Clone or update the configured skill packs (git).
    Sync,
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
        /// Compare retrieval modes (bm25, dense, hybrid, ±rerank) with this embedder.
        #[arg(long)]
        compare: Option<String>,
    },
    /// Skill-hint eval: which skills would be suggested for each message (old vs new rule, sweep).
    Hints {
        /// Message set (TOML: [[case]] text, expect = [...], optional).
        #[arg(long, default_value = "eval/hints/messages.toml")]
        set: PathBuf,
        #[arg(long)]
        verbose: bool,
    },
    /// Learning-dedup eval: pairs of facts labelled duplicate or distinct.
    Dedup {
        /// Pair set (TOML: [[pair]] a, b, dup).
        #[arg(long, default_value = "eval/dedup/pairs.toml")]
        set: PathBuf,
    },
    /// History-hint eval: a knowledge folder (digests + learnings) and a TOML query set.
    History {
        /// Knowledge folder to search (default: the built-in synthetic corpus).
        #[arg(long)]
        corpus: Option<PathBuf>,
        /// Query set (TOML: [[case]] query, expect = ["session or learning id", …] or [] for none;
        /// default: the built-in set).
        #[arg(long)]
        set: Option<PathBuf>,
        /// Keyword search only (ignore the installed embedder).
        #[arg(long)]
        bm25: bool,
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
        SkillCmd::Sync => {
            let packs = config::skill_packs(cfg);
            if packs.is_empty() {
                println!("No skill packs configured (skill_packs in config.toml).");
            }
            for (url, dir) in packs {
                let r = if dir.join(".git").exists() {
                    std::process::Command::new("git").arg("-C").arg(&dir).args(["pull", "--ff-only", "-q"]).status()
                } else {
                    std::fs::create_dir_all(dir.parent().unwrap())?;
                    std::process::Command::new("git").args(["clone", "-q", "--depth", "1", &url]).arg(&dir).status()
                };
                match r {
                    Ok(st) if st.success() => {
                        let n = ql_skills::discover(&dir).len();
                        let rev = std::process::Command::new("git").arg("-C").arg(&dir).args(["log", "-1", "--format=%h %cs"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
                        println!("{url}: {n} skills ({rev}) in {}", dir.display());
                    }
                    Ok(st) => println!("{url}: git failed ({st})"),
                    Err(e) => println!("{url}: git not available ({e})"),
                }
            }
            Ok(())
        }
        SkillCmd::List => {
            let lib = library(cfg)?;
            for s in &lib.skills {
                let d: String = s.description.chars().take(90).collect();
                let warn = if s.problems.is_empty() { "" } else { " ⚠" };
                let avail = if s.missing.is_empty() { String::new() } else { format!(" [{}]", s.availability()) };
                println!("{:<28} {:<8} {:>6} tok{warn}{avail}  {d}", s.name, s.layer.label(), s.tokens());
            }
            if !lib.other_os.is_empty() {
                println!("({} skill(s) for other OSes hidden: {})", lib.other_os.len(), lib.other_os.join(", "));
            }
            for (p, e) in &lib.errors {
                println!("error: {}: {e}", p.display());
            }
            Ok(())
        }
        SkillCmd::Search { query, limit } => {
            let mut lib = library(cfg)?;
            let q = query.join(" ");
            let emb = crate::embedcfg::installed(cfg);
            let qv = emb.as_ref().and_then(|e| {
                lib.attach_vectors(ql_core::embeddings::skill_vectors(&lib, e).ok()?);
                ql_core::embeddings::query_vec(e, &q)
            });
            let hits = match &qv {
                Some(v) => lib.search_with(&q, ql_skills::Mode::Weighted(ql_core::embeddings::KEYWORD_WEIGHT), Some(v), None, limit),
                None => lib.search(&q, limit),
            };
            println!("({} search)", if qv.is_some() { "semantic + keyword" } else { "keyword" });
            for (h, s) in hits {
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

/// Cases whose expected skill exists in the library but is for another OS (`platforms`) can't
/// be answered here: they are skipped and reported, not counted as misses.
fn skipped_for_os<'a>(lib: &Library, cases: &'a [Case]) -> std::collections::BTreeMap<&'a str, usize> {
    let mut m = std::collections::BTreeMap::new();
    for c in cases {
        if !c.expect.is_empty() && lib.other_os.iter().any(|n| *n == c.expect) {
            *m.entry(c.expect.as_str()).or_insert(0) += 1;
        }
    }
    m
}

fn print_skipped(skipped: &std::collections::BTreeMap<&str, usize>) {
    if !skipped.is_empty() {
        let list: Vec<String> = skipped.iter().map(|(n, k)| format!("{n} {k}")).collect();
        println!("skipped (skill not available on {}): {} cases ({})", ql_skills::os(), skipped.values().sum::<usize>(), list.join(", "));
    }
}

pub fn eval(what: EvalCmd, cfg: &Config) -> anyhow::Result<()> {
    let (library, set, verbose, compare) = match what {
        EvalCmd::Skills { library, set, verbose, compare } => (library, set, verbose, compare),
        EvalCmd::History { corpus, set, bm25, verbose } => return crate::historycmd::eval(corpus, set, bm25, verbose, cfg),
        EvalCmd::Hints { set, verbose } => return eval_hints(&set, verbose, cfg),
        EvalCmd::Dedup { set } => return eval_dedup(&set, cfg),
    };
    if let Some(embedder) = compare {
        return compare_modes(&library, &set, &embedder);
    }
    let lib = Library::load(&[], &[(Layer::User, library)]);
    let cases: EvalSet = toml::from_str(&std::fs::read_to_string(&set)?)?;
    let (mut n, mut hit1, mut hit3, mut rr) = (0usize, 0usize, 0usize, 0f64);
    let mut pos_scores = vec![];
    let mut neg_scores = vec![];
    let skipped = skipped_for_os(&lib, &cases.case);
    for c in &cases.case {
        if skipped.contains_key(c.expect.as_str()) {
            continue;
        }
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
    print_skipped(&skipped);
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

fn compare_modes(library: &std::path::Path, set: &std::path::Path, embedder: &str) -> anyhow::Result<()> {
    use ql_skills::Mode;
    let mut lib = Library::load(&[], &[(Layer::User, library.to_path_buf())]);
    let cases: EvalSet = toml::from_str(&std::fs::read_to_string(set)?)?;
    let emb = crate::embedcfg::load_embedder(embedder, true)?;
    let rr = crate::embedcfg::load_reranker(true)?;
    let chunks = lib.chunks();
    let t = std::time::Instant::now();
    lib.attach_vectors(crate::embedcfg::vectors(&emb, &chunks)?);
    println!("embedder {embedder}: {} chunks ready in {:.1?} (cached after first run)\n", chunks.len(), t.elapsed());
    let rerank = |q: &str, docs: &[&str]| rr.score(q, docs).ok();
    let skipped = skipped_for_os(&lib, &cases.case);
    print_skipped(&skipped);
    let modes: Vec<(&str, Mode, bool)> = if std::env::var("QL_EVAL_NO_RERANK").is_ok() {
        vec![("bm25", Mode::Bm25, false), ("dense", Mode::Dense, false), ("hybrid", Mode::Hybrid, false), ("weighted 0.25", Mode::Weighted(0.25), false), ("weighted 0.5", Mode::Weighted(0.5), false)]
    } else {
        vec![
            ("bm25", Mode::Bm25, false),
            ("dense", Mode::Dense, false),
            ("hybrid", Mode::Hybrid, false),
            ("weighted 0.25", Mode::Weighted(0.25), false),
            ("weighted 0.5", Mode::Weighted(0.5), false),
            ("bm25+rerank", Mode::Bm25, true),
            ("hybrid+rerank", Mode::Hybrid, true),
        ]
    };
    println!("{:<15} {:>7} {:>7} {:>6} {:>9} {:>9}   top-1 score: correct (min/median) vs negatives (max)", "mode", "hit@1", "hit@3", "MRR", "avg ms", "p95 ms");
    for (label, mode, use_rr) in modes {
        let (mut n, mut h1, mut h3, mut rrk) = (0usize, 0usize, 0usize, 0f64);
        let mut lat = vec![];
        let (mut pos, mut neg) = (vec![], vec![]);
        for c in &cases.case {
            if skipped.contains_key(c.expect.as_str()) {
                continue;
            }
            let t = std::time::Instant::now();
            let qv = if matches!(mode, Mode::Bm25) { None } else { emb.embed(&[c.query.as_str()]).ok().and_then(|mut v| v.pop()) };
            let hits = lib.search_with(&c.query, mode, qv.as_deref(), if use_rr { Some(&rerank) } else { None }, 5);
            lat.push(t.elapsed().as_secs_f64() * 1000.0);
            let top = hits.first().map(|(h, _)| h.score).unwrap_or(f32::MIN);
            if c.expect.is_empty() {
                neg.push(top);
                continue;
            }
            n += 1;
            let rank = hits.iter().position(|(_, s)| s.name == c.expect);
            if rank == Some(0) {
                h1 += 1;
                pos.push(top);
            }
            if rank.is_some_and(|r| r < 3) {
                h3 += 1;
            }
            if let Some(r) = rank {
                rrk += 1.0 / (r as f64 + 1.0);
            }
            if verbose_miss() && rank != Some(0) {
                let got: Vec<&str> = hits.iter().take(3).map(|(_, s)| s.name.as_str()).collect();
                println!("    {label} MISS {}  → {:?} (want {})", c.query, got, c.expect);
            }
        }
        lat.sort_by(|a, b| a.total_cmp(b));
        let avg = lat.iter().sum::<f64>() / lat.len().max(1) as f64;
        let p95 = lat[((lat.len() as f64 * 0.95) as usize).min(lat.len().saturating_sub(1))];
        pos.sort_by(|a, b| a.total_cmp(b));
        let sep = if !pos.is_empty() && !matches!(mode, Mode::Hybrid) {
            format!("{:.2}/{:.2} vs {:.2}", pos[0], pos[pos.len() / 2], neg.iter().cloned().fold(f32::MIN, f32::max))
        } else {
            String::from("-")
        };
        println!(
            "{label:<15} {:>6.1}% {:>6.1}% {:>6.3} {avg:>9.1} {p95:>9.1}   {sep}",
            100.0 * h1 as f64 / n as f64,
            100.0 * h3 as f64 / n as f64,
            rrk / n as f64
        );
    }
    Ok(())
}

fn verbose_miss() -> bool {
    std::env::var("QL_EVAL_MISSES").is_ok()
}

#[derive(serde::Deserialize)]
struct HintCase {
    text: String,
    #[serde(default)]
    expect: Vec<String>,
    #[serde(default)]
    optional: bool,
}

#[derive(serde::Deserialize)]
struct HintSet {
    case: Vec<HintCase>,
}

/// `qwenlake eval hints`: compare the old score-only rule with `ql_core::hints::select`.
fn eval_hints(set: &std::path::Path, verbose: bool, cfg: &Config) -> anyhow::Result<()> {
    use ql_core::hints::{self, HintConfig};
    let cases: HintSet = toml::from_str(&std::fs::read_to_string(set).map_err(|e| anyhow::anyhow!("{}: {e}", set.display()))?)?;
    let mut lib = library(cfg)?;
    let emb = crate::embedcfg::installed(cfg).ok_or_else(|| anyhow::anyhow!("the embedding model is not installed (qwenlake models install)"))?;
    lib.attach_vectors(ql_core::embeddings::skill_vectors(&lib, &emb).map_err(|e| anyhow::anyhow!(e))?);
    let generic = ql_embed::embed_cached(&emb, hints::GENERIC_TASKS).map_err(|e| anyhow::anyhow!(e))?;
    let w = ql_core::embeddings::KEYWORD_WEIGHT;
    let qvecs: Vec<Vec<f32>> = cases.case.iter().map(|c| ql_core::embeddings::query_vec(&emb, &c.text).unwrap_or_default()).collect();
    println!("library: {} skills · messages: {} ({} want a hint, {} want none, {} optional)", lib.skills.len(), cases.case.len(),
        cases.case.iter().filter(|c| !c.optional && !c.expect.is_empty()).count(), cases.case.iter().filter(|c| !c.optional && c.expect.is_empty()).count(), cases.case.iter().filter(|c| c.optional).count());

    // Score one rule: (correct hints, missed, false hints, wrong-skill hints, total skills suggested)
    let score = |pick: &dyn Fn(usize) -> Vec<String>, show: bool| {
        let (mut ok, mut miss, mut fp, mut wrong, mut shown) = (0, 0, 0, 0, 0);
        for (i, c) in cases.case.iter().enumerate() {
            let got = pick(i);
            shown += got.len();
            let right = got.iter().any(|g| c.expect.contains(g));
            let tag = if c.optional {
                "opt "
            } else if c.expect.is_empty() {
                if got.is_empty() { "ok  " } else { fp += 1; "FP  " }
            } else if right {
                ok += 1;
                "ok  "
            } else if got.is_empty() {
                miss += 1;
                "MISS"
            } else {
                wrong += 1;
                "WRNG"
            };
            if show && (verbose || tag == "FP  " || tag == "MISS" || tag == "WRNG") {
                println!("  {tag} {:<70} → {:?}", c.text.chars().take(70).collect::<String>(), got);
            }
        }
        (ok, miss, fp, wrong, shown)
    };
    let report = |name: &str, r: (usize, usize, usize, usize, usize)| {
        println!("{name}: useful {} · missed {} · wrong skill {} · false hints {} · skills shown {}", r.0, r.1, r.3, r.2, r.4);
    };

    println!("\n== old rule (cosine >= 0.74, up to 2 skills)");
    let old = |i: usize| -> Vec<String> {
        let c = &cases.case[i];
        let found = lib.search_with(&c.text, ql_skills::Mode::Weighted(w), Some(&qvecs[i]), None, 3);
        let top = found.first().map(|(h, _)| h.score).unwrap_or(0.0);
        found.into_iter().filter(|(h, _)| h.score >= 0.74 && h.score >= top * 0.6).take(2).map(|(_, s)| s.name.clone()).collect()
    };
    let r_old = score(&old, true);
    report("old", r_old);

    println!("\n== new rule (named skills, short-message gate, generic-task margin, one skill)");
    let new_cfg = HintConfig::default();
    let new = |i: usize| hints::select(&lib, &cases.case[i].text, Some(&qvecs[i]), &generic, &[], w, &new_cfg).0;
    let r_new = score(&new, true);
    report("new", r_new);

    if verbose {
        println!("\n== all messages: best skill, closest generic, difference (no gates)");
        let open = HintConfig { min_similarity: 0.0, margin: -1.0, min_words: 0, ..new_cfg };
        let mut rows: Vec<(f32, f32, String, String)> = vec![];
        for (i, c) in cases.case.iter().enumerate() {
            if c.optional { continue; }
            let (got, why) = hints::select(&lib, &c.text, Some(&qvecs[i]), &generic, &[], w, &open);
            if let hints::Reason::Score { best, generic: g } = why {
                let label = if c.expect.is_empty() { "none".to_string() } else if got.iter().any(|x| c.expect.contains(x)) { "WANT".into() } else { "want-other".into() };
                rows.push((best, g, label, c.text.chars().take(55).collect()));
            }
        }
        rows.sort_by(|a, b| (b.0 - b.1).total_cmp(&(a.0 - a.1)));
        for (b, g, l, t) in rows { println!("  {b:.3} {g:.3} {:+.3} {l:<10} {t}", b - g); }
        println!("\n== new rule: reasons for misses (best skill score vs closest generic task)");
        for (i, c) in cases.case.iter().enumerate() {
            if c.optional || c.expect.is_empty() { continue; }
            let (got, why) = hints::select(&lib, &c.text, Some(&qvecs[i]), &generic, &[], w, &new_cfg);
            if got.iter().any(|g| c.expect.contains(g)) { continue; }
            let closest = generic.iter().enumerate().map(|(k, g)| (k, qvecs[i].iter().zip(g).map(|(a, b)| a * b).sum::<f32>())).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| hints::GENERIC_TASKS[k]).unwrap_or("");
            println!("  {:<60} {why:?}  closest generic: {closest:?}", c.text.chars().take(60).collect::<String>());
        }
    }
    println!("\n== sweep (min similarity × margin): useful / false hints / wrong skill");
    for ms in [0.72f32, 0.74, 0.76, 0.78] {
        let mut row = format!("  min {ms:.2}:");
        for mg in [0.0f32, 0.02, 0.03, 0.05, 0.08] {
            let c = HintConfig { min_similarity: ms, margin: mg, ..Default::default() };
            let f = |i: usize| hints::select(&lib, &cases.case[i].text, Some(&qvecs[i]), &generic, &[], w, &c).0;
            let r = score(&f, false);
            row += &format!("  m{mg:.2} {}/{}/{}", r.0, r.2, r.3);
        }
        println!("{row}");
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct DedupPair {
    a: String,
    b: String,
    dup: bool,
}

#[derive(serde::Deserialize)]
struct DedupSet {
    pair: Vec<DedupPair>,
}

/// `qwenlake eval dedup`: word overlap and embedding similarity per labelled pair, and thresholds.
fn eval_dedup(set: &std::path::Path, cfg: &Config) -> anyhow::Result<()> {
    use ql_memory::dedup;
    let s: DedupSet = toml::from_str(&std::fs::read_to_string(set).map_err(|e| anyhow::anyhow!("{}: {e}", set.display()))?)?;
    let emb = crate::embedcfg::installed(cfg);
    let cos: Vec<Option<f32>> = match &emb {
        Some(e) => {
            let texts: Vec<String> = s.pair.iter().flat_map(|p| [dedup::clean(&p.a), dedup::clean(&p.b)]).collect();
            let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
            let v = ql_embed::embed_cached(e, &refs).map_err(|e| anyhow::anyhow!(e))?;
            v.chunks(2).map(|c| Some(dedup::cosine(&c[0], &c[1]))).collect()
        }
        None => vec![None; s.pair.len()],
    };
    let jac: Vec<f32> = s.pair.iter().map(|p| dedup::jaccard(&p.a, &p.b)).collect();
    println!("{} pairs ({} duplicates) · embedding model: {}", s.pair.len(), s.pair.iter().filter(|p| p.dup).count(), if emb.is_some() { "yes" } else { "no" });
    println!("  dup   jaccard  cosine  pair");
    for (i, p) in s.pair.iter().enumerate() {
        println!("  {:<5} {:>7.2}  {:>6}  {}", p.dup, jac[i], cos[i].map(|c| format!("{c:.3}")).unwrap_or("-".into()), p.a.chars().take(70).collect::<String>());
    }
    let report = |name: &str, score: &dyn Fn(usize) -> Option<f32>, ts: &[f32], current: f32| {
        println!("\n{name}: threshold → duplicates caught / false alarms");
        for &t in ts {
            let (mut hit, mut fa) = (0, 0);
            for (i, p) in s.pair.iter().enumerate() {
                if score(i).is_some_and(|v| v >= t) {
                    if p.dup { hit += 1 } else { fa += 1 }
                }
            }
            println!("  {t:.2}{} {hit}/{} caught, {fa} false", if (t - current).abs() < 1e-6 { " (current)" } else { "" }, s.pair.iter().filter(|p| p.dup).count());
        }
    };
    report("jaccard", &|i| Some(jac[i]), &[0.25, 0.3, 0.35, 0.4, 0.45, 0.5, 0.6], dedup::JACCARD_MIN);
    if emb.is_some() {
        report("cosine", &|i| cos[i], &[0.80, 0.84, 0.86, 0.88, 0.90, 0.92, 0.94], dedup::COSINE_MIN);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases_for_other_os_skills_are_skipped_not_missed() {
        let root = std::env::temp_dir().join(format!("ql-eval-skip-{}", std::process::id()));
        let other = if ql_skills::os() == "windows" { "linux" } else { "windows" };
        for (name, platforms) in [("here-skill", ql_skills::os()), ("there-skill", other)] {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("SKILL.md"), format!("---\nname: {name}\ndescription: test skill {name}\nmetadata:\n  platforms: {platforms}\n---\n\n# {name}\n\nBody.\n")).unwrap();
        }
        let lib = Library::load(&[], &[(Layer::User, root.clone())]);
        let case = |e: &str| Case { query: "q".into(), expect: e.into() };
        let cases = vec![case("here-skill"), case("there-skill"), case("there-skill"), case(""), case("missing-skill")];
        let skipped = skipped_for_os(&lib, &cases);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(lib.skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["here-skill"]);
        // Only the other-OS skill is skipped; a skill missing from the library still counts as a miss.
        assert_eq!(skipped.into_iter().collect::<Vec<_>>(), [("there-skill", 2)]);
    }
}
