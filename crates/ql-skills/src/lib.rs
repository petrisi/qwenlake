//! Skill library: Agent Skills (agentskills.io) `SKILL.md` folders in layered locations,
//! validated against the spec and indexed for search.
//!
//! Layers (later wins on name clash): built-in (embedded in the binary) → user → project.

pub mod builtin;

use ql_search::{Doc, Hit, SearchIndex, sections};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Builtin,
    /// Skill packs synced from git (`qwenlake skill sync`).
    Pack,
    User,
    Project,
}

impl Layer {
    pub fn label(&self) -> &'static str {
        match self {
            Layer::Builtin => "built-in",
            Layer::Pack => "pack",
            Layer::User => "user",
            Layer::Project => "project",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Frontmatter {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub compatibility: Option<String>,
    /// Spec: string → string map. Non-string values are converted to strings.
    #[serde(default)]
    pub metadata: BTreeMap<String, serde_yaml_ng::Value>,
    #[serde(default, rename = "allowed-tools")]
    pub allowed_tools: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub compatibility: Option<String>,
    pub metadata: BTreeMap<String, String>,
    pub body: String,
    pub layer: Layer,
    /// Skill folder on disk (None for built-in skills).
    pub dir: Option<PathBuf>,
    /// Bundled files relative to `dir` (excluding SKILL.md and `platform/`).
    pub files: Vec<String>,
    pub problems: Vec<String>,
    /// Requirements not met here (`requires-bins`, `requires-env`), e.g. "magick|convert", "SERPER_API_KEY".
    pub missing: Vec<String>,
    /// The skill tracks verification per OS and is not verified on this one.
    pub unverified: bool,
}

/// Current OS as used in skill metadata and platform files: linux, windows, macos.
pub fn os() -> &'static str {
    std::env::consts::OS
}

fn list(meta: &BTreeMap<String, String>, key: &str) -> Vec<String> {
    meta.get(key).map(|v| v.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
}

/// Is an executable on PATH (Windows: also with PATHEXT extensions)?
pub fn on_path(bin: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into()).split(';').map(|e| e.to_lowercase()).chain([String::new()]).collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&path).any(|d| exts.iter().any(|e| d.join(format!("{bin}{e}")).is_file()))
}

/// Unmet requirements: `requires-bins` / `requires-env` plus their `-<os>` variants (comma lists;
/// `a|b` = either is enough).
pub fn missing_requirements(meta: &BTreeMap<String, String>) -> Vec<String> {
    let mut out = vec![];
    for key in ["requires-bins".to_string(), format!("requires-bins-{}", os())] {
        for alt in list(meta, &key) {
            if !alt.split('|').any(|b| on_path(b.trim())) {
                out.push(alt);
            }
        }
    }
    for key in ["requires-env".to_string(), format!("requires-env-{}", os())] {
        for var in meta.get(&key).map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>()).unwrap_or_default() {
            if std::env::var(&var).map(|v| v.trim().is_empty()).unwrap_or(true) {
                out.push(var);
            }
        }
    }
    out
}

impl Skill {
    pub fn tags(&self) -> Vec<String> {
        self.metadata.get("tags").map(|t| t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
    }
    pub fn tokens(&self) -> usize {
        (self.body.len() as f64 / 3.5) as usize
    }
    pub fn pinned(&self) -> bool {
        self.metadata.get("pinned").is_some_and(|v| v == "true")
    }
    /// OSes the skill supports (empty = all).
    pub fn platforms(&self) -> Vec<String> {
        list(&self.metadata, "platforms")
    }
    pub fn for_this_os(&self) -> bool {
        let p = self.platforms();
        p.is_empty() || p.iter().any(|x| x == os())
    }
    /// Short status for listings: "needs magick|convert, exiftool".
    pub fn availability(&self) -> String {
        if self.missing.is_empty() { String::new() } else { format!("needs {} (not available here)", self.missing.join(", ")) }
    }
    /// Text returned to the model when the skill is loaded.
    pub fn render_for_model(&self) -> String {
        let loc = match &self.dir {
            Some(d) => format!(" dir=\"{}\"", d.display()),
            None => String::new(),
        };
        let mut notes = String::new();
        if !self.missing.is_empty() {
            notes.push_str(&format!(
                "Note: requirements not met on this machine: {}. Tell the user what is missing and how to install or set it (see the skill) before relying on it.\n",
                self.missing.join(", ")
            ));
        }
        if self.unverified {
            notes.push_str(&format!(
                "Note: this skill's {} instructions have not been verified on a real {} system yet. Check commands (e.g. --help, -WhatIf, dry runs) before relying on them.\n",
                os(),
                os()
            ));
        }
        let mut s = format!("<skill name=\"{}\" layer=\"{}\"{loc}>\n{notes}{}\n</skill>\n", self.name, self.layer.label(), self.body.trim());
        if let (Some(d), false) = (&self.dir, self.files.is_empty()) {
            s.push_str(&format!(
                "Bundled files (paths in the skill are relative to {}): {}\n",
                d.display(),
                self.files.join(", ")
            ));
        }
        s
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("missing YAML frontmatter (file must start with ---)")]
    NoFrontmatter,
    #[error("frontmatter: {0}")]
    Yaml(String),
}

pub fn parse(text: &str) -> Result<(Frontmatter, String), ParseError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text.strip_prefix("---").ok_or(ParseError::NoFrontmatter)?;
    let rest = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n')).ok_or(ParseError::NoFrontmatter)?;
    let end = rest.find("\n---").ok_or(ParseError::NoFrontmatter)?;
    let yaml = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['-']).trim_start_matches(['\r', '\n']);
    let fm: Frontmatter = serde_yaml_ng::from_str(yaml).map_err(|e| ParseError::Yaml(e.to_string()))?;
    Ok((fm, body.to_string()))
}

/// Spec checks (agentskills.io/specification).
pub fn validate(fm: &Frontmatter, body: &str, dir_name: Option<&str>) -> Vec<String> {
    let mut p = vec![];
    let n = &fm.name;
    if n.is_empty() || n.chars().count() > 64 {
        p.push("name must be 1-64 characters".into());
    }
    if !n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        p.push("name may contain only lowercase letters, digits and hyphens".into());
    }
    if n.starts_with('-') || n.ends_with('-') || n.contains("--") {
        p.push("name must not start/end with a hyphen or contain \"--\"".into());
    }
    if let Some(d) = dir_name {
        if d != n {
            p.push(format!("name \"{n}\" must match its directory name \"{d}\""));
        }
    }
    if fm.description.trim().is_empty() || fm.description.chars().count() > 1024 {
        p.push("description must be 1-1024 characters".into());
    }
    if fm.compatibility.as_ref().is_some_and(|c| c.is_empty() || c.chars().count() > 500) {
        p.push("compatibility must be 1-500 characters".into());
    }
    if fm.metadata.values().any(|v| !matches!(v, serde_yaml_ng::Value::String(_))) {
        p.push("metadata values should be strings".into());
    }
    let lines = body.lines().count();
    if lines > 500 {
        p.push(format!("body has {lines} lines; the spec recommends under 500 (move detail to references/)"));
    }
    p
}

fn yaml_to_string(v: &serde_yaml_ng::Value) -> String {
    match v {
        serde_yaml_ng::Value::String(s) => s.clone(),
        serde_yaml_ng::Value::Bool(b) => b.to_string(),
        serde_yaml_ng::Value::Number(n) => n.to_string(),
        serde_yaml_ng::Value::Sequence(s) => s.iter().map(yaml_to_string).collect::<Vec<_>>().join(", "),
        other => serde_yaml_ng::to_string(other).unwrap_or_default().trim().to_string(),
    }
}

pub fn from_text(text: &str, layer: Layer, dir: Option<PathBuf>) -> Result<Skill, ParseError> {
    let (fm, body) = parse(text)?;
    let dir_name = dir.as_ref().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().to_string());
    let mut problems = validate(&fm, &body, dir_name.as_deref());
    let files: Vec<String> = dir.as_ref().map(|d| list_files(d)).unwrap_or_default().into_iter().filter(|f| !f.starts_with("platform/")).collect();
    let metadata: BTreeMap<String, String> = fm.metadata.iter().map(|(k, v)| (k.clone(), yaml_to_string(v))).collect();
    // Platform file for this OS is part of the skill text; other OSes' files are never shown.
    let mut body = body;
    if let Some(d) = &dir {
        let pdir = d.join("platform");
        if pdir.is_dir() {
            let declared = list(&metadata, "platforms");
            let expected: Vec<String> = if declared.is_empty() { vec!["linux".into(), "windows".into()] } else { declared };
            for o in &expected {
                if !pdir.join(format!("{o}.md")).is_file() {
                    problems.push(format!("platform/{o}.md is missing"));
                }
            }
            if let Ok(t) = std::fs::read_to_string(pdir.join(format!("{}.md", os()))) {
                body = format!("{}\n\n{}\n", body.trim_end(), t.trim());
            }
        }
    }
    let unverified = metadata.keys().any(|k| k.starts_with("verified-"))
        && metadata.get(&format!("verified-{}", os())).is_none_or(|v| v.trim().is_empty() || v.trim().eq_ignore_ascii_case("no"));
    let missing = missing_requirements(&metadata);
    Ok(Skill {
        name: fm.name.clone(),
        description: fm.description.trim().to_string(),
        compatibility: fm.compatibility.clone(),
        metadata,
        body,
        layer,
        dir,
        files,
        problems,
        missing,
        unverified,
    })
}

fn list_files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, d: &Path, depth: usize, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "__pycache__" || name.ends_with(".pyc") || out.len() >= 100 {
                continue;
            }
            if p.is_dir() && depth < 3 {
                walk(base, &p, depth + 1, out);
            } else if p.is_file() && !(depth == 0 && name == "SKILL.md") {
                out.push(p.strip_prefix(base).unwrap_or(&p).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, 0, &mut out);
    out
}

/// Find SKILL.md files under `root` (the root itself, or up to 3 levels of folders).
pub fn discover(root: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if d.join("SKILL.md").is_file() {
            out.push(d.to_path_buf());
            return; // a skill's own subfolders are its resources
        }
        if depth >= 3 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for p in dirs {
            if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
                continue;
            }
            walk(&p, depth + 1, out);
        }
    }
    let mut out = vec![];
    walk(root, 0, &mut out);
    out
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Library({} skills, {} roots)", self.skills.len(), self.roots.len())
    }
}

fn header_text(s: &Skill) -> String {
    let tags = s.tags().join(", ");
    if tags.is_empty() { format!("{}: {}", s.name, s.description) } else { format!("{}: {} ({tags})", s.name, s.description) }
}

fn fingerprint(roots: &[(Layer, PathBuf)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (_, root) in roots {
        for dir in discover(root) {
            for f in [dir.join("SKILL.md"), dir.join("platform").join(format!("{}.md", os()))] {
                f.hash(&mut h);
                if let Ok(m) = std::fs::metadata(&f) {
                    m.len().hash(&mut h);
                    m.modified().ok().hash(&mut h);
                }
            }
        }
    }
    h.finish()
}

pub struct Library {
    builtin: &'static [(&'static str, &'static str)],
    pub roots: Vec<(Layer, PathBuf)>,
    fingerprint: u64,
    pub skills: Vec<Skill>,
    /// Lower-layer skills hidden by a same-named skill in a higher layer.
    pub shadowed: Vec<Skill>,
    /// Folders that could not be loaded, with the reason.
    pub errors: Vec<(PathBuf, String)>,
    /// Skills for other OSes (`platforms`), not offered here.
    pub other_os: Vec<String>,
    index: SearchIndex,
    dense: Option<ql_search::hybrid::VectorIndex>,
}

/// Reranking function: (query, candidate texts) → relevance scores.
pub type RerankFn<'a> = &'a dyn Fn(&str, &[&str]) -> Option<Vec<f32>>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Bm25,
    Dense,
    Hybrid,
    /// Dense-led fusion: keyword ranking counts with this weight (dense = 1).
    Weighted(f32),
}

impl Library {
    /// `builtin`: embedded (name, SKILL.md text) pairs. `roots`: on-disk locations by layer.
    pub fn load(builtin: &'static [(&'static str, &'static str)], roots: &[(Layer, PathBuf)]) -> Self {
        let mut all: Vec<Skill> = vec![];
        let mut errors = vec![];
        for (name, text) in builtin {
            match from_text(text, Layer::Builtin, None) {
                Ok(s) => all.push(s),
                Err(e) => errors.push((PathBuf::from(format!("<built-in {name}>")), e.to_string())),
            }
        }
        for (layer, root) in roots {
            for dir in discover(root) {
                match std::fs::read_to_string(dir.join("SKILL.md")).map_err(|e| e.to_string()).and_then(|t| from_text(&t, *layer, Some(dir.clone())).map_err(|e| e.to_string())) {
                    Ok(s) => all.push(s),
                    Err(e) => errors.push((dir, e)),
                }
            }
        }
        let other_os: Vec<String> = all.iter().filter(|s| !s.for_this_os()).map(|s| s.name.clone()).collect();
        all.retain(|s| s.for_this_os());
        // Precedence: higher layer wins; within a layer, the first root listed wins.
        all.sort_by(|a, b| b.layer.cmp(&a.layer));
        let mut skills: Vec<Skill> = vec![];
        let mut shadowed = vec![];
        for s in all {
            if skills.iter().any(|x| x.name == s.name) {
                shadowed.push(s);
            } else {
                skills.push(s);
            }
        }
        skills.sort_by(|a, b| a.name.cmp(&b.name));
        let mut index = SearchIndex::in_memory().expect("in-memory index");
        for s in &skills {
            let title = format!("{} {}", s.name, s.name.replace('-', " "));
            let tags = s.tags().join(" ");
            let _ = index.add(&Doc { header: true, kind: "skill".into(), parent: s.name.clone(), title, desc: s.description.clone(), tags, ..Default::default() });
            for (heading, body) in sections(&s.body) {
                let _ = index.add(&Doc { kind: "skill".into(), parent: s.name.clone(), section: heading, body, ..Default::default() });
            }
        }
        let _ = index.commit();
        Library { builtin, roots: roots.to_vec(), fingerprint: fingerprint(roots), skills, shadowed, errors, other_os, index, dense: None }
    }

    /// Texts to embed: one header chunk (name, description, tags) and one per section.
    pub fn chunks(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        for s in &self.skills {
            out.push((s.name.clone(), header_text(s)));
            for (h, b) in sections(&s.body) {
                let t: String = format!("{}: {h}\n{b}", s.name).chars().take(1500).collect();
                out.push((s.name.clone(), t));
            }
        }
        out
    }

    /// Attach chunk vectors (same order as `chunks()`), enabling dense and hybrid search.
    pub fn attach_vectors(&mut self, vectors: ql_search::hybrid::VectorIndex) {
        self.dense = Some(vectors);
    }

    pub fn has_vectors(&self) -> bool {
        self.dense.as_ref().is_some_and(|d| !d.is_empty())
    }

    /// Search with a retrieval mode; `qvec` is the query embedding (needed for Dense/Hybrid),
    /// `rerank` optionally reorders the top candidates.
    pub fn search_with(&self, query: &str, mode: Mode, qvec: Option<&[f32]>, rerank: Option<RerankFn>, limit: usize) -> Vec<(Hit, &Skill)> {
        let depth = 20;
        let bm25: Vec<Hit> = self.index.search(query, Some("skill"), depth).unwrap_or_default();
        let dense = match (self.dense.as_ref(), qvec) {
            (Some(d), Some(q)) if !matches!(mode, Mode::Bm25) => d.search(q, depth),
            _ => vec![],
        };
        let order: Vec<String> = match mode {
            Mode::Bm25 => bm25.iter().map(|h| h.parent.clone()).collect(),
            Mode::Dense if !dense.is_empty() => dense.iter().map(|h| h.parent.clone()).collect(),
            Mode::Dense => bm25.iter().map(|h| h.parent.clone()).collect(),
            Mode::Hybrid => ql_search::hybrid::rrf(
                &[bm25.iter().map(|h| h.parent.clone()).collect(), dense.iter().map(|h| h.parent.clone()).collect()],
                60.0,
            )
            .into_iter()
            .map(|(p, _)| p)
            .collect(),
            Mode::Weighted(w) => ql_search::hybrid::rrf_weighted(
                &[dense.iter().map(|h| h.parent.clone()).collect(), bm25.iter().map(|h| h.parent.clone()).collect()],
                &[1.0, w],
                10.0,
            )
            .into_iter()
            .map(|(p, _)| p)
            .collect(),
        };
        let dense_score = |p: &str| dense.iter().find(|d| d.parent == p).map(|d| d.score);
        let hit_for = |p: &str, score: f32| -> Hit {
            bm25.iter().find(|h| h.parent == p).cloned().map(|h| Hit { score, ..h }).unwrap_or_else(|| Hit {
                parent: p.to_string(),
                kind: "skill".into(),
                score,
                section: String::new(),
                snippet: dense
                    .iter()
                    .find(|d| d.parent == p)
                    .map(|d| d.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(180).collect())
                    .unwrap_or_default(),
                meta: String::new(),
            })
        };
        let mut ranked: Vec<(String, f32)> = order
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let sc = match mode {
                    Mode::Bm25 => bm25.iter().find(|h| &h.parent == p).map(|h| h.score).unwrap_or(0.0),
                    Mode::Dense | Mode::Weighted(_) => dense_score(p).unwrap_or(0.0),
                    Mode::Hybrid => 1.0 / (i as f32 + 1.0),
                };
                (p.clone(), sc)
            })
            .collect();
        if let Some(rr) = rerank {
            let n = ranked.len().min(10);
            let texts: Vec<String> = ranked[..n]
                .iter()
                .map(|(p, _)| {
                    let s = self.get(p);
                    let best = match (self.dense.as_ref(), qvec) {
                        (Some(d), Some(q)) => d.best_text(p, q).map(String::from),
                        _ => None,
                    }
                    .or_else(|| bm25.iter().find(|h| &h.parent == p).map(|h| h.snippet.replace(['«', '»'], "")))
                    .unwrap_or_default();
                    format!("{}\n{}", s.map(header_text).unwrap_or_default(), best).chars().take(1200).collect()
                })
                .collect();
            let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
            if let Some(scores) = rr(query, &refs) {
                for (i, sc) in scores.into_iter().enumerate() {
                    ranked[i].1 = sc;
                }
                let (head, _) = ranked.split_at_mut(n);
                head.sort_by(|a, b| b.1.total_cmp(&a.1));
            }
        }
        ranked.into_iter().take(limit).filter_map(|(p, sc)| self.get(&p).map(|s| (hit_for(&p, sc), s))).collect()
    }

    /// True if any SKILL.md was added, removed or modified since loading.
    pub fn is_stale(&self) -> bool {
        fingerprint(&self.roots) != self.fingerprint
    }

    pub fn reload(&self) -> Self {
        Self::load(self.builtin, &self.roots)
    }

    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.name == name)
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<(Hit, &Skill)> {
        self.index
            .search(query, Some("skill"), limit)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|h| self.get(&h.parent).map(|s| (h, s)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "---\nname: nfs-debug\ndescription: Debug NFS mounts, stale file handles and export permissions.\nmetadata:\n  tags: nfs, storage\n  version: 1.0\n---\n# NFS\n\n## Stale handles\nRemount with `mount -o remount`.\n";

    #[test]
    fn parses_and_validates() {
        let s = from_text(S, Layer::User, None).unwrap();
        assert_eq!(s.name, "nfs-debug");
        assert_eq!(s.tags(), vec!["nfs", "storage"]);
        assert_eq!(s.metadata["version"], "1.0");
        assert_eq!(s.problems, vec!["metadata values should be strings"]);
        let bad = "---\nname: Bad--Name\ndescription: \"\"\n---\nbody";
        let (fm, body) = parse(bad).unwrap();
        let p = validate(&fm, &body, Some("other"));
        assert_eq!(p.len(), 4, "{p:?}");
        assert!(parse("no frontmatter").is_err());
    }

    #[test]
    fn layers_precedence_and_search() {
        let tmp = std::env::temp_dir().join(format!("ql-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let user = tmp.join("user");
        let proj = tmp.join("proj");
        for (root, desc) in [(&user, "User version."), (&proj, "Project version of NFS help.")] {
            let d = root.join("storage").join("nfs-debug");
            std::fs::create_dir_all(d.join("scripts")).unwrap();
            std::fs::write(d.join("SKILL.md"), S.replace("Debug NFS mounts, stale file handles and export permissions.", desc)).unwrap();
            std::fs::write(d.join("scripts/check.sh"), "#!/bin/sh\n").unwrap();
        }
        let lib = Library::load(&[("hello", "---\nname: hello\ndescription: Greets.\n---\nHi")], &[(Layer::User, user), (Layer::Project, proj)]);
        assert_eq!(lib.skills.len(), 2);
        let nfs = lib.get("nfs-debug").unwrap();
        assert_eq!(nfs.layer, Layer::Project);
        assert_eq!(nfs.files, vec!["scripts/check.sh"]);
        assert_eq!(lib.shadowed.len(), 1);
        let hits = lib.search("stale handle remount", 3);
        assert_eq!(hits[0].1.name, "nfs-debug");
        assert!(nfs.render_for_model().contains("Bundled files"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn platform_files_requirements_and_verification() {
        let root = std::env::temp_dir().join(format!("ql-plat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |name: &str, meta: &str, files: &[(&str, &str)]| {
            let d = root.join(name);
            std::fs::create_dir_all(d.join("platform")).unwrap();
            std::fs::write(d.join("SKILL.md"), format!("---\nname: {name}\ndescription: Test skill {name} for platform handling.\nmetadata:\n{meta}---\n# {name}\n\n## Concepts\nShared text.\n")).unwrap();
            for (f, t) in files {
                std::fs::write(d.join(f), t).unwrap();
            }
        };
        let this = os();
        let other = if this == "windows" { "linux" } else { "windows" };
        mk(
            "shots",
            &format!("  platforms: linux, windows\n  requires-bins: sh|cmd, qwenlake-test-missing-tool\n  requires-env: QL_TEST_MISSING_ENV_VAR\n  verified-{this}: no\n"),
            &[(&format!("platform/{this}.md"), "## On this OS\nUse native-tool-here."), (&format!("platform/{other}.md"), "## Other\nOTHER-OS-ONLY-COMMAND")],
        );
        mk("elsewhere", &format!("  platforms: {other}\n"), &[(&format!("platform/{other}.md"), "x")]);
        mk("halfdone", "  tags: x\n", &[(&format!("platform/{this}.md"), "y")]);
        let lib = Library::load(&[], &[(Layer::Pack, root.clone())]);
        let s = lib.get("shots").unwrap();
        assert!(s.body.contains("native-tool-here") && !s.body.contains("OTHER-OS-ONLY-COMMAND"));
        assert!(!s.files.iter().any(|f| f.starts_with("platform/")));
        assert_eq!(s.missing, vec!["qwenlake-test-missing-tool", "QL_TEST_MISSING_ENV_VAR"]);
        assert!(s.unverified);
        let r = s.render_for_model();
        assert!(r.contains("requirements not met") && r.contains("not been verified"));
        assert!(lib.get("elsewhere").is_none() && lib.other_os == vec!["elsewhere"]);
        assert!(lib.get("halfdone").unwrap().problems.iter().any(|p| p.contains(&format!("platform/{other}.md is missing"))));
        // the platform text is searchable; other-OS text is not
        assert_eq!(lib.search("native-tool-here", 3).first().map(|(_, s)| s.name.as_str()), Some("shots"));
        assert!(lib.search("OTHER-OS-ONLY-COMMAND", 3).iter().all(|(_, s)| s.name != "shots"));
        // a skill without verified-* keys is not flagged
        assert!(!lib.get("halfdone").unwrap().unverified);
        let _ = std::fs::remove_dir_all(root);
    }
}
