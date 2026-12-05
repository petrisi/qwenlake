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
    User,
    Project,
}

impl Layer {
    pub fn label(&self) -> &'static str {
        match self {
            Layer::Builtin => "built-in",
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
    /// Bundled files relative to `dir` (excluding SKILL.md).
    pub files: Vec<String>,
    pub problems: Vec<String>,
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
    /// Text returned to the model when the skill is loaded.
    pub fn render_for_model(&self) -> String {
        let loc = match &self.dir {
            Some(d) => format!(" dir=\"{}\"", d.display()),
            None => String::new(),
        };
        let mut s = format!("<skill name=\"{}\" layer=\"{}\"{loc}>\n{}\n</skill>\n", self.name, self.layer.label(), self.body.trim());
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
    let problems = validate(&fm, &body, dir_name.as_deref());
    let files = dir.as_ref().map(|d| list_files(d)).unwrap_or_default();
    Ok(Skill {
        name: fm.name.clone(),
        description: fm.description.trim().to_string(),
        compatibility: fm.compatibility.clone(),
        metadata: fm.metadata.iter().map(|(k, v)| (k.clone(), yaml_to_string(v))).collect(),
        body,
        layer,
        dir,
        files,
        problems,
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
            if name.starts_with('.') || out.len() >= 100 {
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

fn fingerprint(roots: &[(Layer, PathBuf)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (_, root) in roots {
        for dir in discover(root) {
            let f = dir.join("SKILL.md");
            f.hash(&mut h);
            if let Ok(m) = std::fs::metadata(&f) {
                m.len().hash(&mut h);
                m.modified().ok().hash(&mut h);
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
    index: SearchIndex,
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
        Library { builtin, roots: roots.to_vec(), fingerprint: fingerprint(roots), skills, shadowed, errors, index }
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
}
