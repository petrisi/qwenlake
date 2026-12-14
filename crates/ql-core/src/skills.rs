//! The `skill` tool: search / load / unload / list over the skill library.
//! Loaded-skill state is derived from the session log, so it survives resume and compaction.

use crate::log::{EditKind, Entry};
use crate::tools::ToolOutcome;
use ql_provider::ToolDef;
use ql_skills::Library;
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn definition(lib: &Library) -> ToolDef {
    ToolDef {
        name: "skill".into(),
        description: format!(
            "Access the skill library ({} skills): reusable instructions for procedures, tools and domains. \
             Before a specialized task, `search` with a short description of the need; `load` the best match and follow it. \
             Unload a skill when done with it; this is free, and its text is removed when space is needed. Add a one-line \
             `note` of anything worth keeping. `list` shows all skills. Paths inside a skill are relative to its dir; read bundled files with \
             `read` and run scripts with `shell`.",
            lib.skills.len()
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["search", "load", "unload", "list"]},
                "query": {"type": "string", "description": "search: what you need, in plain words"},
                "name": {"type": "string", "description": "load/unload: skill name"},
                "note": {"type": "string", "description": "unload: optional one-line takeaway to keep in context"}
            },
            "required": ["action"]
        }),
    }
}

pub enum Effect {
    Loaded,
    Unload { name: String, note: Option<String> },
    /// Loaded again while its unload was pending: the text is still in context.
    CancelUnload { name: String },
}

/// An unload the model asked for whose text is still in the context (see `Entry::UnloadRequested`).
#[derive(Debug, Clone, PartialEq)]
pub struct PendingUnload {
    pub name: String,
    pub target: String,
    pub note: Option<String>,
    pub tokens: usize,
}

/// Unloads requested but not applied yet, oldest first.
pub fn pending_unloads(entries: &[Entry]) -> Vec<PendingUnload> {
    let loaded = loaded_from_log(entries);
    let mut pending: Vec<PendingUnload> = vec![];
    for e in entries {
        match e {
            Entry::UnloadRequested { name, target, note, .. } => {
                if let Some(l) = loaded.iter().find(|l| &l.entry_id == target) {
                    pending.retain(|p| &p.name != name);
                    pending.push(PendingUnload { name: name.clone(), target: target.clone(), note: note.clone(), tokens: l.tokens });
                }
            }
            Entry::UnloadCancelled { name } => pending.retain(|p| &p.name != name),
            _ => {}
        }
    }
    // Applied (or compacted away) since: the text is no longer in the context.
    pending.retain(|p| loaded.iter().any(|l| l.entry_id == p.target));
    pending
}

/// A `read` of one of a skill's own files (a reference), still in the context.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceRead {
    /// Id of the ToolResult entry.
    pub entry_id: String,
    /// The path as the model gave it.
    pub path: String,
    pub tokens: usize,
}

/// Successful `read`s of files inside `dir` (a skill's folder) whose results are still in the
/// context: unloading the skill drops them too. Relative paths are resolved against `cwd`.
pub fn reference_reads(entries: &[Entry], dir: &std::path::Path, cwd: &std::path::Path) -> Vec<ReferenceRead> {
    let norm = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let dir = norm(dir);
    let view = crate::compact::View::of(entries);
    let mut paths: HashMap<&str, String> = HashMap::new();
    let mut out = vec![];
    for e in entries {
        match e {
            Entry::Assistant { tool_calls, .. } => {
                for c in tool_calls.iter().filter(|c| c.name == "read") {
                    let v: Value = serde_json::from_str(&c.arguments).unwrap_or(Value::Null);
                    if let Some(p) = v["path"].as_str() {
                        paths.insert(c.id.as_str(), p.to_string());
                    }
                }
            }
            Entry::ToolResult { id, call_id, output, is_error: false, .. } => {
                let Some(p) = paths.get(call_id.as_str()) else { continue };
                if view.replaced.contains_key(id.as_str()) || view.dropped.contains(id.as_str()) || view.anchors.contains_key(id.as_str()) {
                    continue;
                }
                if norm(&cwd.join(p)).starts_with(&dir) {
                    out.push(ReferenceRead { entry_id: id.clone(), path: p.clone(), tokens: (output.len() as f64 / 3.5) as usize });
                }
            }
            _ => {}
        }
    }
    out
}

/// Skills the model works with: loaded and not unloaded (pending unloads count as unloaded).
pub fn active_from_log(entries: &[Entry]) -> Vec<Loaded> {
    let pending = pending_unloads(entries);
    loaded_from_log(entries).into_iter().filter(|l| !pending.iter().any(|p| p.target == l.entry_id)).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub name: String,
    /// Id of the ToolResult entry holding the skill text.
    pub entry_id: String,
    pub tokens: usize,
}

/// Skill texts currently in the context, oldest first (pending unloads included).
pub fn loaded_from_log(entries: &[Entry]) -> Vec<Loaded> {
    let mut call_names: HashMap<&str, String> = HashMap::new();
    let mut loaded: Vec<Loaded> = vec![];
    for e in entries {
        match e {
            Entry::Assistant { tool_calls, .. } => {
                for c in tool_calls.iter().filter(|c| c.name == "skill") {
                    let v: Value = serde_json::from_str(&c.arguments).unwrap_or(Value::Null);
                    if v["action"] == "load" {
                        if let Some(n) = v["name"].as_str() {
                            call_names.insert(c.id.as_str(), n.to_string());
                        }
                    }
                }
            }
            Entry::ToolResult { id, call_id, output, is_error: false, .. } => {
                if let Some(name) = call_names.get(call_id.as_str()) {
                    if output.starts_with("<skill ") {
                        loaded.retain(|l| &l.name != name);
                        loaded.push(Loaded { name: name.clone(), entry_id: id.clone(), tokens: (output.len() as f64 / 3.5) as usize });
                    }
                }
            }
            Entry::ContextEdit { kind: EditKind::Unload | EditKind::Compact, targets, .. } => {
                loaded.retain(|l| !targets.contains(&l.entry_id));
            }
            _ => {}
        }
    }
    loaded
}

/// Semantic matches within this cosine distance of the best one are shown; weaker ones are left
/// out (measured on the pack's retrieval eval: 0.05 cut no correct skill, 5 → 2.9 results shown).
pub const SEARCH_TAIL_MARGIN: f32 = 0.05;

/// Drop results far below the best match (always keeps the best).
pub fn trim_tail<T>(hits: Vec<(ql_search::Hit, T)>) -> Vec<(ql_search::Hit, T)> {
    let Some(top) = hits.first().map(|(h, _)| h.score) else { return hits };
    hits.into_iter().filter(|(h, _)| h.score >= top - SEARCH_TAIL_MARGIN).collect()
}

/// `loaded`: active skills (`active_from_log`); `pending`: names whose unload is pending.
pub fn execute(lib: &Library, arguments: &str, loaded: &[Loaded], pending: &[String], qvec: Option<&[f32]>) -> (ToolOutcome, Option<Effect>) {
    let ok = |s: String| ToolOutcome { output: s, is_error: false, diff: None, images: vec![] };
    let v: Value = match serde_json::from_str(arguments) {
        Ok(v) => v,
        Err(e) => return (ToolOutcome::error(format!("invalid JSON arguments: {e}")), None),
    };
    let is_loaded = |n: &str| loaded.iter().any(|l| l.name == n);
    match v["action"].as_str().unwrap_or("") {
        "search" => {
            let q = v["query"].as_str().unwrap_or("").trim();
            if q.is_empty() {
                return (ToolOutcome::error("search needs a `query`".into()), None);
            }
            let hits = match qvec {
                Some(v) if lib.has_vectors() => trim_tail(lib.search_with(q, ql_skills::Mode::Weighted(crate::embeddings::KEYWORD_WEIGHT), Some(v), None, 5)),
                _ => lib.search(q, 5),
            };
            if hits.is_empty() {
                return (ok(format!("No skills match \"{q}\". Try other words, or `list`.")), None);
            }
            let mut out = format!("Skills matching \"{q}\" (best first):\n");
            for (h, s) in hits {
                let mark = if is_loaded(&s.name) { " [loaded]" } else { "" };
                let avail = if s.missing.is_empty() { String::new() } else { format!(" [{}]", s.availability()) };
                out.push_str(&format!("\n- {}{mark} ({}, ~{} tokens){avail}: {}\n", s.name, s.layer.label(), s.tokens(), s.description));
                if !h.snippet.trim().is_empty() {
                    let sec = if h.section.is_empty() { String::new() } else { format!("§ {} — ", h.section) };
                    out.push_str(&format!("  match: {sec}{}\n", h.snippet.trim()));
                }
            }
            (ok(out), None)
        }
        "list" => {
            let mut out = format!("{} skills:\n", lib.skills.len());
            for s in lib.skills.iter().take(200) {
                let d: String = s.description.chars().take(110).collect();
                let mark = if is_loaded(&s.name) { " [loaded]" } else { "" };
                let avail = if s.missing.is_empty() { String::new() } else { format!(" [{}]", s.availability()) };
                out.push_str(&format!("- {}{mark}{avail}: {d}\n", s.name));
            }
            if lib.skills.len() > 200 {
                out.push_str("… (use search for the rest)\n");
            }
            (ok(out), None)
        }
        "load" => {
            let name = v["name"].as_str().unwrap_or("");
            match lib.get(name) {
                None => {
                    let near: Vec<String> = lib.search(name, 3).into_iter().map(|(_, s)| s.name.clone()).collect();
                    (ToolOutcome::error(format!("No skill named \"{name}\". Similar: {}", if near.is_empty() { "none".into() } else { near.join(", ") })), None)
                }
                Some(_) if pending.iter().any(|p| p == name) => (ok(format!("\"{name}\" is still in context.")), Some(Effect::CancelUnload { name: name.into() })),
                Some(_) if is_loaded(name) => (ok(format!("Skill \"{name}\" is already loaded; its instructions are earlier in the context.")), None),
                Some(s) => (ok(s.render_for_model()), Some(Effect::Loaded)),
            }
        }
        "unload" => {
            let name = v["name"].as_str().unwrap_or("");
            if pending.iter().any(|p| p == name) {
                return (ok(format!("\"{name}\" is already unloaded.")), None);
            }
            if !is_loaded(name) {
                let names: Vec<&str> = loaded.iter().map(|l| l.name.as_str()).collect();
                return (ToolOutcome::error(format!("\"{name}\" is not loaded. Loaded: {}", if names.is_empty() { "none".into() } else { names.join(", ") })), None);
            }
            let note = v["note"].as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            (ok(format!("Unloaded \"{name}\". Its text stays in context until space is needed.")), Some(Effect::Unload { name: name.into(), note }))
        }
        other => (ToolOutcome::error(format!("unknown action \"{other}\" (use search, load, unload or list)")), None),
    }
}

/// Short listing of always-available skills for the system prompt (built-in, project, pinned).
pub fn prompt_section(lib: &Library) -> String {
    // Built-in and project skills are listed; user and pack libraries are found through search.
    let featured: Vec<_> = lib.skills.iter().filter(|s| s.pinned() || matches!(s.layer, ql_skills::Layer::Builtin | ql_skills::Layer::Project)).take(25).collect();
    let mut s = format!(
        "\n\nSkills: the `skill` tool searches a library of {} skills (procedures, CLI usage, domain knowledge). \
         For anything specialized, search before improvising. Load what you need, unload it when done.",
        lib.skills.len()
    );
    if !featured.is_empty() {
        s.push_str(" Always available:");
        for k in featured {
            let d: String = k.description.chars().take(140).collect();
            s.push_str(&format!("\n- {}: {d}", k.name));
        }
    }
    s
}

#[cfg(test)]
mod tests {

    #[test]
    fn search_tail_is_trimmed_but_the_best_kept() {
        let h = |p: &str, score: f32| (ql_search::Hit { parent: p.into(), kind: "skill".into(), score, section: String::new(), snippet: String::new(), meta: String::new() }, ());
        let names = |v: Vec<(ql_search::Hit, ())>| v.into_iter().map(|(h, _)| h.parent).collect::<Vec<_>>();
        assert_eq!(names(trim_tail(vec![h("account", 0.83), h("web", 0.75), h("data", 0.73)])), vec!["account"]);
        assert_eq!(names(trim_tail(vec![h("img", 0.81), h("shot", 0.77), h("gen", 0.77), h("web", 0.75)])), vec!["img", "shot", "gen"]);
        assert!(trim_tail(Vec::<(ql_search::Hit, ())>::new()).is_empty());
    }

    use super::*;
    use crate::log::{UserSource, new_id};
    use ql_provider::ToolCall;

    fn lib() -> Library {
        Library::load(ql_skills::builtin::BUILTIN, &[])
    }

    #[test]
    fn search_load_unload_flow() {
        let l = lib();
        let (o, _) = execute(&l, r#"{"action":"search","query":"write a new skill"}"#, &[], &[], None);
        assert!(o.output.contains("skill-authoring"), "{}", o.output);
        let (o, e) = execute(&l, r#"{"action":"load","name":"skill-authoring"}"#, &[], &[], None);
        assert!(o.output.starts_with("<skill name=\"skill-authoring\""));
        assert!(matches!(e, Some(Effect::Loaded)));

        let cid = new_id();
        let mut entries = vec![
            Entry::User { id: new_id(), text: "x".into(), source: UserSource::Typed, images: vec![] },
            Entry::Assistant {
                id: new_id(),
                model: "m".into(),
                reasoning: None,
                text: String::new(),
                tool_calls: vec![ToolCall { id: cid.clone(), name: "skill".into(), arguments: r#"{"action":"load","name":"skill-authoring"}"#.into() }],
                finish_reason: None,
                interrupted: false,
                ts: None,
            },
            Entry::ToolResult { id: "res1".into(), call_id: cid, name: "skill".into(), output: o.output, is_error: false, diff: None , images: vec![]},
        ];
        let loaded = loaded_from_log(&entries);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].entry_id, "res1");
        let (o, e) = execute(&l, r#"{"action":"unload","name":"skill-authoring","note":"names must match folders"}"#, &loaded, &[], None);
        assert_eq!(o.output, "Unloaded \"skill-authoring\". Its text stays in context until space is needed.");
        assert!(matches!(e, Some(Effect::Unload { .. })));
        // pending: unloaded for the model, text still in context
        entries.push(Entry::UnloadRequested { id: new_id(), name: "skill-authoring".into(), target: "res1".into(), note: Some("names must match folders".into()) });
        let p = pending_unloads(&entries);
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].target.as_str(), p[0].note.as_deref()), ("res1", Some("names must match folders")));
        assert!(active_from_log(&entries).is_empty());
        assert_eq!(loaded_from_log(&entries).len(), 1);
        let names = vec!["skill-authoring".to_string()];
        let (o, e) = execute(&l, r#"{"action":"unload","name":"skill-authoring"}"#, &[], &names, None);
        assert_eq!(o.output, "\"skill-authoring\" is already unloaded.");
        assert!(e.is_none(), "a repeated unload adds no second pending entry");
        let (o, e) = execute(&l, r#"{"action":"load","name":"skill-authoring"}"#, &[], &names, None);
        assert_eq!(o.output, "\"skill-authoring\" is still in context.");
        assert!(matches!(e, Some(Effect::CancelUnload { .. })));
        entries.push(Entry::UnloadCancelled { name: "skill-authoring".into() });
        assert!(pending_unloads(&entries).is_empty());
        assert_eq!(active_from_log(&entries).len(), 1);
        // unloaded again, then applied: gone from both lists
        entries.push(Entry::UnloadRequested { id: new_id(), name: "skill-authoring".into(), target: "res1".into(), note: None });
        entries.push(Entry::ContextEdit { id: new_id(), kind: EditKind::Unload, targets: vec!["res1".into()], replacement: "[unloaded]".into() });
        assert!(loaded_from_log(&entries).is_empty());
        assert!(pending_unloads(&entries).is_empty());
        let (o, _) = execute(&l, r#"{"action":"load","name":"nope"}"#, &[], &[], None);
        assert!(o.is_error);
    }

    /// Unloading a skill also drops the reads of its own files (references), by absolute or
    /// relative path; reads elsewhere, failed reads and results already replaced stay.
    #[test]
    fn reference_reads_finds_reads_inside_the_skill_dir() {
        let root = std::env::temp_dir().join(format!("ql-refreads-{}", std::process::id()));
        let skill = root.join("skills").join("kicad");
        std::fs::create_dir_all(skill.join("references")).unwrap();
        std::fs::write(skill.join("references").join("install.md"), "x").unwrap();
        std::fs::write(root.join("notes.md"), "x").unwrap();
        let abs = skill.join("references").join("install.md").display().to_string();
        let call = |id: &str, path: &str| Entry::Assistant {
            id: new_id(),
            model: "m".into(),
            reasoning: None,
            text: String::new(),
            tool_calls: vec![ToolCall { id: id.into(), name: "read".into(), arguments: serde_json::json!({ "path": path }).to_string() }],
            finish_reason: None,
            interrupted: false,
            ts: None,
        };
        let result = |id: &str, call: &str, err: bool| Entry::ToolResult { id: id.into(), call_id: call.into(), name: "read".into(), output: "text".into(), is_error: err, diff: None, images: vec![] };
        let mut entries = vec![
            call("c1", &abs),
            result("r1", "c1", false),
            call("c2", "skills/kicad/references/install.md"),
            result("r2", "c2", false),
            call("c3", "notes.md"),
            result("r3", "c3", false),
            call("c4", "skills/kicad/references/missing.md"),
            result("r4", "c4", true),
            call("c5", "skills/kicad/../kicad/references/install.md"),
            result("r5", "c5", false),
        ];
        let ids = |e: &[Entry]| reference_reads(e, &skill, &root).into_iter().map(|r| r.entry_id).collect::<Vec<_>>();
        assert_eq!(ids(&entries), vec!["r1", "r2", "r5"]);
        entries.push(Entry::ContextEdit { id: new_id(), kind: EditKind::Unload, targets: vec!["r2".into()], replacement: "[gone]".into() });
        assert_eq!(ids(&entries), vec!["r1", "r5"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
