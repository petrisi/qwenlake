//! Cross-session memory: session logs, digests and learnings, searchable through one index.
//!
//! Files are the source of truth (sessions: local JSONL; digests + learnings: the knowledge
//! folder, usually a git repo). The search index is a local cache rebuilt incrementally.

pub mod files;
pub mod project;
pub mod proposals;
pub mod redact;
pub mod sync;

use files::{Digest, read_digest, read_learning};
use ql_search::hybrid::VectorIndex;
use ql_search::{Doc, SearchIndex};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct Paths {
    pub knowledge: PathBuf,
    pub sessions: PathBuf,
    pub index: PathBuf,
}

impl Paths {
    pub fn new(knowledge: Option<PathBuf>, sessions: Option<PathBuf>) -> Self {
        let data = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("qwenlake");
        let cache = dirs::cache_dir().unwrap_or_else(|| data.clone()).join("qwenlake");
        Paths {
            knowledge: knowledge.unwrap_or_else(|| data.join("knowledge")),
            sessions: sessions.unwrap_or_else(|| data.join("sessions")),
            index: cache.join("history-index"),
        }
    }
}

// ------------------------------------------------------------------ session log parsing

/// Summary info from a session JSONL file (parsed loosely; unknown lines are skipped).
#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub id: String,
    pub path: PathBuf,
    pub started: String,
    pub cwd: String,
    pub host: String,
    pub project: String,
    pub model: String,
    pub agent_name: Option<String>,
    /// "subagent" for sessions run by the agent tool.
    pub role: Option<String>,
    pub first_user: String,
    /// user (typed/queued/voice) + assistant entries
    pub turns: usize,
    pub entries: Vec<Value>,
}

pub fn read_session(path: &Path) -> Option<SessionInfo> {
    let text = std::fs::read_to_string(path).ok()?;
    let entries: Vec<Value> = text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect();
    let start = entries.first().filter(|e| e["type"] == "session_start")?;
    let md = &start["metadata"];
    let is_turn = |e: &&Value| (e["type"] == "user" && !matches!(e["source"].as_str(), Some("shell") | Some("hint"))) || e["type"] == "assistant";
    let first_user = entries.iter().find(|e| e["type"] == "user" && matches!(e["source"].as_str(), Some("typed") | Some("queued") | Some("voice"))).and_then(|e| e["text"].as_str()).unwrap_or("").to_string();
    Some(SessionInfo {
        id: start["id"].as_str()?.to_string(),
        path: path.to_path_buf(),
        started: start["created_at"].as_str().unwrap_or("").to_string(),
        cwd: start["cwd"].as_str().unwrap_or("").to_string(),
        host: start["host"].as_str().unwrap_or("").to_string(),
        project: md["project"].as_str().map(String::from).unwrap_or_else(|| start["cwd"].as_str().unwrap_or("").to_string()),
        model: start["model"].as_str().unwrap_or("").to_string(),
        agent_name: md["agent_name"].as_str().map(String::from),
        role: md["role"].as_str().map(String::from),
        turns: entries.iter().filter(is_turn).count(),
        first_user,
        entries,
    })
}

pub fn session_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect();
    v.sort();
    v
}

fn trunc(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut i = n;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    format!("{}…", &s[..i])
}

fn tail(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut i = s.len() - n;
    while !s.is_char_boundary(i) {
        i += 1;
    }
    format!("…{}", &s[i..])
}

/// Condensed, redacted transcript of a session (for `history show --full` and digests).
pub fn render_transcript(info: &SessionInfo, max_chars: usize) -> String {
    let mut out = String::new();
    for e in &info.entries {
        let line = match e["type"].as_str().unwrap_or("") {
            "user" => {
                let who = match e["source"].as_str() {
                    Some("shell") => "user ran shell",
                    Some("hint") => continue,
                    _ => "user",
                };
                format!("[{who}]\n{}\n", trunc(e["text"].as_str().unwrap_or(""), 4000))
            }
            "assistant" => {
                let mut s = String::new();
                if let Some(t) = e["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    s.push_str(&format!("[assistant]\n{}\n", trunc(t, 4000)));
                }
                for c in e["tool_calls"].as_array().into_iter().flatten() {
                    s.push_str(&format!("[calls {}] {}\n", c["name"].as_str().unwrap_or(""), trunc(c["arguments"].as_str().unwrap_or(""), 600)));
                }
                s
            }
            "tool_result" => {
                let st = if e["is_error"].as_bool() == Some(true) { "error" } else { "ok" };
                format!("[{} → {st}] {}\n", e["name"].as_str().unwrap_or(""), trunc(e["output"].as_str().unwrap_or(""), 1200))
            }
            "context_edit" if e["kind"] == "compact" => format!("[context compacted; summary]\n{}\n", trunc(e["replacement"].as_str().unwrap_or(""), 6000)),
            _ => continue,
        };
        out.push_str(&line);
        out.push('\n');
    }
    let out = redact::redact(&out);
    if out.len() > max_chars {
        let half = max_chars / 2;
        format!("{}\n[… {} chars omitted …]\n{}", trunc(&out, half), out.len() - max_chars, tail(&out, half))
    } else {
        out
    }
}

fn session_docs(info: &SessionInfo, source: &str) -> Vec<Doc> {
    let meta = json!({
        "id": info.id, "started": info.started, "project": info.project, "cwd": info.cwd,
        "host": info.host, "title": trunc(&info.first_user.replace('\n', " "), 120), "digest": false,
        "log": info.path.display().to_string(),
    })
    .to_string();
    let doc = |header: bool, section: &str, body: String| Doc {
        header,
        kind: "session".into(),
        parent: info.id.clone(),
        section: section.into(),
        body: if header { String::new() } else { redact::redact(&body) },
        title: if header { redact::redact(&trunc(&info.first_user, 400)) } else { String::new() },
        tags: if header { project::short_name(&info.project).to_string() } else { String::new() },
        source: source.into(),
        meta: meta.clone(),
        ..Default::default()
    };
    let mut docs = vec![doc(true, "", String::new())];
    for e in &info.entries {
        match e["type"].as_str().unwrap_or("") {
            "user" => match e["source"].as_str() {
                Some("hint") => {}
                Some("shell") => docs.push(doc(false, "user shell", trunc(e["text"].as_str().unwrap_or(""), 1500))),
                _ => docs.push(doc(false, "user", trunc(e["text"].as_str().unwrap_or(""), 3000))),
            },
            "assistant" => {
                if let Some(t) = e["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    docs.push(doc(false, "assistant", trunc(t, 3000)));
                }
                let cmds: Vec<String> = e["tool_calls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| {
                        let a: Value = serde_json::from_str(c["arguments"].as_str().unwrap_or("{}")).unwrap_or(Value::Null);
                        a["command"].as_str().or(a["path"].as_str()).or(a["query"].as_str()).map(|s| format!("{} {}", c["name"].as_str().unwrap_or(""), trunc(s, 400)))
                    })
                    .collect();
                if !cmds.is_empty() {
                    docs.push(doc(false, "commands", cmds.join("\n")));
                }
            }
            "tool_result" if e["is_error"].as_bool() == Some(true) => {
                docs.push(doc(false, "error", tail(e["output"].as_str().unwrap_or(""), 600)));
            }
            _ => {}
        }
    }
    docs
}

fn digest_docs(d: &Digest, source: &str) -> Vec<Doc> {
    let m = &d.meta;
    let meta = json!({
        "id": m.session, "started": m.started, "project": m.project, "cwd": m.cwd, "host": m.host,
        "title": m.title, "digest": true, "path": d.path.display().to_string(),
    })
    .to_string();
    let goal = ql_search::sections(&d.body).into_iter().find(|(h, _)| h.eq_ignore_ascii_case("goal")).map(|(_, b)| b).unwrap_or_default();
    let mut docs = vec![Doc {
        header: true,
        kind: "session".into(),
        parent: m.session.clone(),
        title: m.title.clone(),
        desc: goal,
        tags: format!("{} {}", m.tags.join(" "), project::short_name(&m.project)),
        source: source.into(),
        meta: meta.clone(),
        ..Default::default()
    }];
    for (h, b) in ql_search::sections(&d.body) {
        docs.push(Doc { kind: "session".into(), parent: m.session.clone(), section: format!("digest: {h}"), body: b, source: source.into(), meta: meta.clone(), ..Default::default() });
    }
    docs
}

fn learning_docs(l: &files::Learning, source: &str) -> Vec<Doc> {
    let m = &l.meta;
    let meta = json!({
        "id": m.id, "subjects": m.subjects, "scope": m.scope, "host": m.host, "project": m.project,
        "verified_at": m.verified_at, "path": l.path.display().to_string(), "fact": trunc(&l.fact, 600),
    })
    .to_string();
    vec![
        Doc {
            header: true,
            kind: "learning".into(),
            parent: m.id.clone(),
            title: m.subjects.join(" "),
            desc: trunc(&l.fact, 400),
            tags: format!("{} {}", m.scope, m.host.clone().unwrap_or_default()),
            source: source.into(),
            meta: meta.clone(),
            ..Default::default()
        },
        Doc { kind: "learning".into(), parent: m.id.clone(), body: l.fact.clone(), source: source.into(), meta, ..Default::default() },
    ]
}

// ------------------------------------------------------------------ the memory index

#[derive(Debug, Clone, Default)]
pub struct SearchOpts {
    /// Boost results from this project.
    pub project: Option<String>,
    /// Leave this session out (typically the current one).
    pub exclude_session: Option<String>,
    pub limit: usize,
    /// Query embedding (enables hybrid search when vectors are attached).
    pub qvec: Option<Vec<f32>>,
}

#[derive(Debug, Clone)]
pub struct SessionHit {
    pub id: String,
    pub title: String,
    pub started: String,
    pub project: String,
    pub digest: bool,
    pub score: f32,
    /// Cosine similarity of the best embedded chunk (when vectors are attached).
    pub similarity: Option<f32>,
    pub section: String,
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct LearningHit {
    pub id: String,
    pub fact: String,
    pub subjects: Vec<String>,
    pub scope: String,
    pub host: Option<String>,
    pub verified_at: String,
    pub score: f32,
    pub similarity: Option<f32>,
    pub stale: bool,
}

#[derive(Debug, Default, Clone)]
pub struct RefreshStats {
    pub updated: usize,
    pub removed: usize,
    pub read_only: bool,
}

pub struct Memory {
    pub paths: Paths,
    ix: SearchIndex,
    dense: Option<Dense>,
}

struct Dense {
    sessions: VectorIndex,
    learnings: VectorIndex,
    /// parent → meta JSON (for hits found only by dense search)
    meta: HashMap<String, String>,
}

/// A piece of memory text to embed.
#[derive(Debug, Clone)]
pub struct Chunk {
    pub kind: &'static str,
    pub parent: String,
    pub text: String,
    pub meta: String,
}

/// Dense-led weighted RRF of dense and keyword rankings (or keyword only).
fn fuse(bm25: &[ql_search::Hit], dense: &[ql_search::hybrid::DenseHit]) -> Vec<(String, f32)> {
    if dense.is_empty() {
        return bm25.iter().map(|h| (h.parent.clone(), h.score)).collect();
    }
    ql_search::hybrid::rrf_weighted(&[dense.iter().map(|h| h.parent.clone()).collect(), bm25.iter().map(|h| h.parent.clone()).collect()], &[1.0, 0.5], 10.0)
}

fn stamp(p: &Path) -> String {
    std::fs::metadata(p)
        .map(|m| format!("{}:{}", m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0), m.len()))
        .unwrap_or_default()
}

impl Memory {
    pub fn open(paths: Paths) -> Result<Self, String> {
        let (ix, fresh) = SearchIndex::open(&paths.index).map_err(|e| e.to_string())?;
        if fresh {
            let _ = std::fs::remove_file(paths.index.join("manifest.json"));
        }
        let mut m = Memory { paths, ix, dense: None };
        m.refresh()?;
        Ok(m)
    }

    /// Re-index changed session logs, digests and learnings (incremental, by mtime+size).
    pub fn refresh(&mut self) -> Result<RefreshStats, String> {
        if !self.ix.try_lock() {
            return Ok(RefreshStats { read_only: true, ..Default::default() });
        }
        let mpath = self.paths.index.join("manifest.json");
        let old: BTreeMap<String, String> = std::fs::read_to_string(&mpath).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let mut now: BTreeMap<String, String> = BTreeMap::new();
        let mut stats = RefreshStats::default();
        let sources: Vec<(PathBuf, u8)> = session_files(&self.paths.sessions)
            .into_iter()
            .map(|p| (p, 0))
            .chain(files::digest_files(&self.paths.knowledge).into_iter().map(|p| (p, 1)))
            .chain(files::learning_files(&self.paths.knowledge).into_iter().map(|p| (p, 2)))
            .collect();
        for (p, kind) in sources {
            let key = p.display().to_string();
            let st = stamp(&p);
            now.insert(key.clone(), st.clone());
            if old.get(&key) == Some(&st) {
                continue;
            }
            self.ix.delete_source(&key).map_err(|e| e.to_string())?;
            let docs = match kind {
                0 => read_session(&p).map(|i| session_docs(&i, &key)).unwrap_or_default(),
                1 => read_digest(&p).map(|d| digest_docs(&d, &key)).unwrap_or_default(),
                _ => read_learning(&p).map(|l| learning_docs(&l, &key)).unwrap_or_default(),
            };
            for d in &docs {
                self.ix.add(d).map_err(|e| e.to_string())?;
            }
            stats.updated += 1;
        }
        for k in old.keys().filter(|k| !now.contains_key(*k)) {
            self.ix.delete_source(k).map_err(|e| e.to_string())?;
            stats.removed += 1;
        }
        if stats.updated + stats.removed > 0 {
            self.ix.commit().map_err(|e| e.to_string())?;
            std::fs::write(&mpath, serde_json::to_string(&now).unwrap_or_default()).map_err(|e| e.to_string())?;
        } else {
            self.ix.unlock();
        }
        Ok(stats)
    }

    /// Text worth embedding: session titles, digest goal/outcome/learned, learnings.
    /// Raw transcript turns stay keyword-only (cheap to keep current, rarely needed semantically).
    pub fn semantic_chunks(&self) -> Vec<Chunk> {
        let mut out = vec![];
        let mut digested = std::collections::HashSet::new();
        for p in files::digest_files(&self.paths.knowledge) {
            let Some(d) = read_digest(&p) else { continue };
            let meta = json!({"id": d.meta.session, "started": d.meta.started, "project": d.meta.project, "title": d.meta.title}).to_string();
            out.push(Chunk { kind: "session", parent: d.meta.session.clone(), text: format!("{} ({})", d.meta.title, d.meta.tags.join(", ")), meta: meta.clone() });
            for (h, b) in ql_search::sections(&d.body) {
                if ["goal", "outcome", "learned"].contains(&h.to_lowercase().as_str()) {
                    out.push(Chunk { kind: "session", parent: d.meta.session.clone(), text: trunc(&format!("{}: {h}\n{b}", d.meta.title), 1500), meta: meta.clone() });
                }
            }
            digested.insert(d.meta.session);
        }
        for p in session_files(&self.paths.sessions) {
            let Some(i) = read_session(&p) else { continue };
            if digested.contains(&i.id) || i.first_user.trim().is_empty() {
                continue;
            }
            let meta = json!({"id": i.id, "started": i.started, "project": i.project, "title": trunc(&i.first_user.replace('\n', " "), 120)}).to_string();
            out.push(Chunk { kind: "session", parent: i.id.clone(), text: trunc(&redact::redact(&i.first_user), 1500), meta });
        }
        for p in files::learning_files(&self.paths.knowledge) {
            let Some(l) = read_learning(&p) else { continue };
            let meta = json!({"id": l.meta.id, "subjects": l.meta.subjects, "scope": l.meta.scope, "host": l.meta.host, "project": l.meta.project,
                "verified_at": l.meta.verified_at, "fact": trunc(&l.fact, 600)})
            .to_string();
            out.push(Chunk { kind: "learning", parent: l.meta.id.clone(), text: format!("{}: {}", l.meta.subjects.join(", "), trunc(&l.fact, 1200)), meta });
        }
        out
    }

    /// Attach embeddings of `semantic_chunks()` (same order) to enable hybrid search.
    pub fn attach_vectors(&mut self, chunks: &[Chunk], vectors: &[Option<Vec<f32>>], dim: usize) {
        let mut d = Dense { sessions: VectorIndex::new(dim), learnings: VectorIndex::new(dim), meta: HashMap::new() };
        for (c, v) in chunks.iter().zip(vectors) {
            let Some(v) = v else { continue };
            let ix = if c.kind == "learning" { &mut d.learnings } else { &mut d.sessions };
            ix.push(&c.parent, &c.text, v);
            d.meta.entry(c.parent.clone()).or_insert_with(|| c.meta.clone());
        }
        self.dense = Some(d);
    }

    pub fn has_vectors(&self) -> bool {
        self.dense.is_some()
    }

    /// Ranked past sessions and learnings. With `o.qvec` and attached vectors: dense-led fusion
    /// (dense ranking weight 1, keyword ranking weight 0.5); `similarity` carries the cosine.
    pub fn search(&self, query: &str, o: &SearchOpts) -> (Vec<SessionHit>, Vec<LearningHit>) {
        let limit = o.limit.max(1);
        let today = chrono::Utc::now();
        let digests: HashMap<String, PathBuf> = files::digest_files(&self.paths.knowledge)
            .into_iter()
            .filter_map(|p| {
                let stem = p.file_stem()?.to_string_lossy().to_string();
                stem.get(11..).map(|id| (id.to_string(), p.clone()))
            })
            .collect();
        let dense = self.dense.as_ref().zip(o.qvec.as_deref());

        // ---- sessions
        let bm25 = self.ix.search(query, Some("session"), limit * 3).unwrap_or_default();
        let dhits = dense.map(|(d, q)| d.sessions.search(q, limit * 3)).unwrap_or_default();
        let fused = fuse(&bm25, &dhits);
        let mut sessions: Vec<SessionHit> = fused
            .into_iter()
            .filter(|(p, _)| o.exclude_session.as_deref() != Some(p.as_str()))
            .filter_map(|(parent, fscore)| {
                let bh = bm25.iter().find(|h| h.parent == parent);
                let dh = dhits.iter().find(|h| h.parent == parent);
                let meta_s = bh.map(|h| h.meta.clone()).or_else(|| dense.and_then(|(d, _)| d.meta.get(&parent).cloned()))?;
                let m: Value = serde_json::from_str(&meta_s).unwrap_or(Value::Null);
                let started = m["started"].as_str().unwrap_or("").to_string();
                let project = m["project"].as_str().unwrap_or("").to_string();
                let age_days = chrono::DateTime::parse_from_rfc3339(&started).map(|t| (today - t.with_timezone(&chrono::Utc)).num_hours() as f32 / 24.0).unwrap_or(365.0);
                let base = if dense.is_some() { fscore } else { bh.map(|h| h.score).unwrap_or(0.0) };
                let mut score = base * (1.0 + 0.3 * (-age_days.max(0.0) / 30.0).exp());
                if o.project.as_deref().is_some_and(|p| p == project) {
                    score *= 1.3;
                }
                let dg = digests.get(&parent).and_then(|p| read_digest(p));
                if dg.is_some() {
                    score *= 1.15;
                }
                let title = dg.as_ref().map(|d| d.meta.title.clone()).unwrap_or_else(|| m["title"].as_str().unwrap_or("").to_string());
                let (section, snippet) = match (bh, dh) {
                    (Some(b), _) => (b.section.clone(), b.snippet.clone()),
                    (None, Some(d)) => ("semantic".into(), trunc(&d.text.replace('\n', " "), 180)),
                    _ => (String::new(), String::new()),
                };
                Some(SessionHit { id: parent, title, started, project, digest: dg.is_some(), score, similarity: dh.map(|d| d.score), section, snippet })
            })
            .collect();
        sessions.sort_by(|a, b| b.score.total_cmp(&a.score));
        sessions.truncate(limit);

        // ---- learnings
        let bm25 = self.ix.search(query, Some("learning"), limit * 2).unwrap_or_default();
        let dhits = dense.map(|(d, q)| d.learnings.search(q, limit * 2)).unwrap_or_default();
        let mut learnings: Vec<LearningHit> = fuse(&bm25, &dhits)
            .into_iter()
            .filter_map(|(parent, fscore)| {
                let bh = bm25.iter().find(|h| h.parent == parent);
                let dh = dhits.iter().find(|h| h.parent == parent);
                let meta_s = bh.map(|h| h.meta.clone()).or_else(|| dense.and_then(|(d, _)| d.meta.get(&parent).cloned()))?;
                let m: Value = serde_json::from_str(&meta_s).unwrap_or(Value::Null);
                let verified = m["verified_at"].as_str().unwrap_or("").to_string();
                let stale = chrono::NaiveDate::parse_from_str(&verified, "%Y-%m-%d").map(|d| (today.date_naive() - d).num_days() > 180).unwrap_or(false);
                let mut score = if dense.is_some() { fscore } else { bh.map(|h| h.score).unwrap_or(0.0) };
                if o.project.is_some() && m["project"].as_str() == o.project.as_deref() {
                    score *= 1.2;
                }
                Some(LearningHit {
                    id: parent,
                    fact: m["fact"].as_str().unwrap_or("").to_string(),
                    subjects: m["subjects"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
                    scope: m["scope"].as_str().unwrap_or("general").to_string(),
                    host: m["host"].as_str().map(String::from),
                    verified_at: verified,
                    score,
                    similarity: dh.map(|d| d.score),
                    stale,
                })
            })
            .collect();
        learnings.sort_by(|a, b| b.score.total_cmp(&a.score));
        learnings.truncate(limit);
        (sessions, learnings)
    }

    /// Learnings similar to `fact` that share a subject (dedup check before adding).
    pub fn similar_learnings(&self, fact: &str, subjects: &[String], min_score: f32) -> Vec<LearningHit> {
        let q = format!("{} {}", subjects.join(" "), fact);
        let (_, l) = self.search(&q, &SearchOpts { limit: 5, ..Default::default() });
        let subj: Vec<String> = subjects.iter().map(|s| s.to_lowercase()).collect();
        l.into_iter().filter(|h| h.score >= min_score && h.subjects.iter().any(|s| subj.contains(&s.to_lowercase()))).collect()
    }
}

/// Sessions whose log grew since their digest (or that have none), oldest activity excluded
/// if younger than `min_idle`. Most recent first.
pub fn sessions_needing_digest(paths: &Paths, exclude: Option<&str>, min_idle: std::time::Duration, min_turns: usize) -> Vec<SessionInfo> {
    let digests: HashMap<String, usize> = files::digest_files(&paths.knowledge).iter().filter_map(|p| read_digest(p)).map(|d| (d.meta.session, d.meta.covered)).collect();
    let mut out: Vec<(SystemTime, SessionInfo)> = session_files(&paths.sessions)
        .into_iter()
        .filter_map(|p| {
            let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            if mtime.elapsed().unwrap_or_default() < min_idle {
                return None;
            }
            let info = read_session(&p)?;
            if Some(info.id.as_str()) == exclude || info.role.as_deref() == Some("subagent") || info.turns < min_turns || digests.get(&info.id).is_some_and(|c| *c >= info.turns) {
                return None;
            }
            Some((mtime, info))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, i)| i).collect()
}

/// Session-start hint: learnings plus the key sections (Outcome, Learned) of the best digests
/// inline, so the agent can act on them without opening anything.
pub fn render_hint(knowledge: &Path, sessions: &[SessionHit], learnings: &[LearningHit]) -> String {
    let mut s = String::new();
    if !learnings.is_empty() {
        s.push_str("Learnings:\n");
        for l in learnings {
            let stale = if l.stale { " (possibly stale)" } else { "" };
            s.push_str(&format!("- [{}{stale}] {}\n", l.id, l.fact.replace('\n', " ")));
        }
    }
    for (i, h) in sessions.iter().enumerate() {
        let date = h.started.get(..10).unwrap_or("");
        s.push_str(&format!("\nPast session {} · {} · {} · \"{}\"\n", date, project::short_name(&h.project), h.id, h.title));
        let digest = files::find_digest(knowledge, &h.id);
        match (i, digest) {
            // Full key sections for the top two digests; a pointer for the rest.
            (0 | 1, Some(d)) => {
                for (head, body) in ql_search::sections(&d.body) {
                    if ["outcome", "learned"].contains(&head.to_lowercase().as_str()) {
                        s.push_str(&format!("{head}:\n{}\n", trunc(body.trim(), 1500)));
                    }
                }
            }
            _ => {
                if !h.snippet.trim().is_empty() {
                    s.push_str(&format!("match: {}\n", h.snippet.trim()));
                }
            }
        }
    }
    s.push_str("\nMore: qwenlake history show <id> (digest) or --full (transcript).");
    s
}

/// Agent-oriented text rendering of search results.
pub fn render_results(query: &str, sessions: &[SessionHit], learnings: &[LearningHit]) -> String {
    let mut s = String::new();
    if !learnings.is_empty() {
        s.push_str("Learnings (durable facts):\n");
        for l in learnings {
            let about = match (&l.scope[..], &l.host) {
                ("host", Some(h)) => format!(" [about host {h}]"),
                _ => String::new(),
            };
            let stale = if l.stale { " (possibly stale)" } else { "" };
            s.push_str(&format!("- {} ({}; verified {}{stale}){about}: {}\n", l.id, l.subjects.join(", "), l.verified_at, l.fact.replace('\n', " ")));
        }
        s.push('\n');
    }
    if sessions.is_empty() && learnings.is_empty() {
        return format!("Nothing found for \"{query}\".");
    }
    if !sessions.is_empty() {
        s.push_str(&format!("Past sessions matching \"{query}\":\n"));
        for h in sessions {
            let date = h.started.get(..10).unwrap_or("");
            let kind = if h.digest { "digest" } else { "log" };
            s.push_str(&format!("- {} · {} · {} · \"{}\" ({kind})\n", date, project::short_name(&h.project), &h.id, h.title));
            if !h.snippet.trim().is_empty() {
                s.push_str(&format!("  match [{}]: {}\n", h.section, h.snippet.trim()));
            }
        }
        s.push_str("Open one with: qwenlake history show <id>   (add --full for the transcript)\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_session(dir: &Path, id: &str, started: &str, project: &str, user: &str, cmd: &str) {
        let lines = [
            json!({"type":"session_start","id":id,"created_at":started,"cwd":"/w","host":"h","os":"linux","model":"m","metadata":{"project":project}}),
            json!({"type":"user","id":"u1","text":user,"source":"typed"}),
            json!({"type":"assistant","id":"a1","model":"m","text":"","tool_calls":[{"id":"c1","name":"shell","arguments":json!({"command":cmd}).to_string()}],"finish_reason":null,"interrupted":false}),
            json!({"type":"tool_result","id":"t1","call_id":"c1","name":"shell","output":"done","is_error":false}),
            json!({"type":"assistant","id":"a2","model":"m","text":"Fixed it.","finish_reason":"stop","interrupted":false}),
        ];
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(format!("{id}.jsonl")), lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n")).unwrap();
    }

    #[test]
    fn index_search_and_incremental_refresh() {
        let root = std::env::temp_dir().join(format!("ql-mem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths { knowledge: root.join("k"), sessions: root.join("s"), index: root.join("ix") };
        let now = chrono::Utc::now().to_rfc3339();
        write_session(&paths.sessions, "s1", &now, "github.com/x/nas", "nfs share shows stale file handle", "umount -l /mnt/share && mount /mnt/share");
        write_session(&paths.sessions, "s2", &now, "github.com/x/web", "nginx returns 502", "systemctl restart app");
        let mut m = Memory::open(paths.clone()).unwrap();
        let (s, _) = m.search("stale handle on the nfs mount", &SearchOpts { limit: 3, ..Default::default() });
        assert_eq!(s[0].id, "s1");
        assert!(!s[0].digest);

        // digest for s1 and a learning; refresh picks them up incrementally
        let meta = files::DigestMeta { session: "s1".into(), title: "Fix NFS stale handles".into(), project: "github.com/x/nas".into(), started: now.clone(), covered: 3, ..Default::default() };
        files::write_digest(&paths.knowledge, &meta, "## Goal\nFix stale handles.\n## Learned\nLazy unmount then remount.").unwrap();
        let lm = files::LearningMeta { id: "nas01-abc123".into(), subjects: vec!["nas01".into(), "nfs".into()], scope: "host".into(), host: Some("nas01".into()), verified_at: "2026-12-05".into(), ..Default::default() };
        files::write_learning(&paths.knowledge, &lm, "nas01 exports live in /etc/exports.d; reload with exportfs -ra").unwrap();
        let st = m.refresh().unwrap();
        assert_eq!(st.updated, 2);
        let (s, l) = m.search("nfs exports reload", &SearchOpts { limit: 3, exclude_session: Some("s2".into()), ..Default::default() });
        assert!(s[0].digest);
        assert_eq!(l[0].id, "nas01-abc123");
        let r = render_results("nfs", &s, &l);
        assert!(r.contains("[about host nas01]") && r.contains("qwenlake history show"));
        assert_eq!(m.refresh().unwrap().updated, 0, "nothing changed");

        // needs-digest: s1 covered, s2 not
        let need = sessions_needing_digest(&paths, None, std::time::Duration::ZERO, 2);
        assert_eq!(need.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["s2"]);
        let sim = m.similar_learnings("exports are in /etc/exports.d", &["nfs".into()], 1.0);
        assert_eq!(sim.len(), 1);
        drop(m);
        let _ = std::fs::remove_dir_all(&root);
    }
}
