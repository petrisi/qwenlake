//! `qwenlake models refresh` and `models update`: keep the model registry current.
//!
//! refresh: compares the registry with what the API key can call (`/models`), the public
//! QwenCloud Token Plan catalog and, if installed, `qwencloud models info`; optionally probes new
//! text models; with --write appends entries for them to `models.toml`. Nothing else is changed.
//! update: fetches a published registry snapshot into `registry.toml` (validated before saving).

use ql_provider::models::{self, Registry};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

pub const CATALOG_URL: &str = "https://alioth-intl.alicdn.com/skills-info/models/references/qwencloud-token-plan-models.md";
pub const REGISTRY_URL: &str = "https://raw.githubusercontent.com/petrisi/qwenlake/main/crates/ql-provider/registry.toml";

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Text,
    Image,
    Video,
    Tts,
    Asr,
    Realtime,
}

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub id: String,
    pub brand: String,
    pub capability: String,
}

impl CatalogEntry {
    pub fn kind(&self) -> Kind {
        let c = self.capability.to_lowercase();
        if c.contains("realtime") {
            Kind::Realtime
        } else if c.contains("speech synthesis") {
            Kind::Tts
        } else if c.contains("speech recognition") {
            Kind::Asr
        } else if c.contains("video generation") {
            Kind::Video
        } else if c.contains("image generation") {
            Kind::Image
        } else {
            Kind::Text
        }
    }
    pub fn vision(&self) -> bool {
        self.capability.to_lowercase().contains("visual")
    }
}

/// Model rows of one plan section of the catalog ("Individual" or "Team").
pub fn parse_catalog(md: &str, plan: &str) -> Vec<CatalogEntry> {
    let mut out = vec![];
    let mut on = false;
    for line in md.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            on = h.to_lowercase().contains(&format!("token plan {}", plan.to_lowercase()));
            continue;
        }
        if !on || !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cells.len() >= 3 && cells[1].starts_with('`') {
            out.push(CatalogEntry { brand: cells[0].into(), id: cells[1].trim_matches('`').into(), capability: cells[2].into() });
        }
    }
    out
}

/// Catalog date ("Catalog checked: YYYY-MM-DD").
pub fn catalog_date(md: &str) -> Option<String> {
    let i = md.find("Catalog checked:")?;
    md[i + 16..].split_whitespace().next().map(|s| s.trim_end_matches('.').to_string())
}

async fn api_models(base: &str, key: &str) -> Result<Vec<String>, String> {
    let r = reqwest::Client::new()
        .get(format!("{}/models", base.trim_end_matches('/')))
        .bearer_auth(key)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    let v: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
    let mut ids: Vec<String> = v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect();
    ids.sort();
    Ok(ids)
}

async fn get_text(url: &str) -> Result<String, String> {
    let r = reqwest::Client::new().get(url).timeout(std::time::Duration::from_secs(30)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    r.text().await.map_err(|e| e.to_string())
}

/// Context window from `qwencloud models info <id> --format json`, if the CLI is installed.
/// Read-only; the output schema is not documented, so any numeric field named like a context
/// or input-token limit is accepted.
fn cli_context(id: &str) -> Option<u64> {
    let out = std::process::Command::new(if cfg!(windows) { "qwencloud.cmd" } else { "qwencloud" })
        .args(["models", "info", id, "--format", "json"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    fn walk(v: &serde_json::Value, best: &mut Option<u64>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    let k = k.to_lowercase();
                    if (k.contains("context") || k.contains("max_input") || k.contains("maxinput")) && x.as_u64().is_some_and(|n| n >= 1024) {
                        *best = Some(best.unwrap_or(0).max(x.as_u64().unwrap()));
                    }
                    walk(x, best);
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, best)),
            _ => {}
        }
    }
    let mut best = None;
    walk(&v, &mut best);
    best
}

fn cli_installed() -> bool {
    std::process::Command::new(if cfg!(windows) { "qwencloud.cmd" } else { "qwencloud" }).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// TOML for a new text model entry.
pub fn entry_toml(e: &CatalogEntry, context: Option<u64>, note: &str) -> String {
    let qwen = e.id.starts_with("qwen");
    let reasoning = e.capability.to_lowercase().contains("reasoning");
    let mut s = format!("[[model]]\nid = \"{}\"\nvision = {}\n", e.id, e.vision());
    match context {
        Some(c) => s += &format!("context = {c}\n"),
        None => s += "# context unknown: qwenlake assumes 128k until set\n",
    }
    s += &format!("thinking = \"{}\"\n", if reasoning { "toggle" } else { "none" });
    if reasoning && qwen {
        s += "thinking_params = { enable_thinking = true }\n";
    }
    s += &format!("replay_reasoning = {}\n", reasoning);
    s += &format!("notes = \"{}\"\n", note.replace('"', "'"));
    s
}

pub struct Report {
    pub new_text: Vec<CatalogEntry>,
    pub new_media: Vec<CatalogEntry>,
    pub missing: Vec<String>,
    pub vision_mismatch: Vec<(String, bool, bool)>,
}

/// Compare the registry with the API list and the catalog.
pub fn diff(reg: &Registry, api: &[String], catalog: &[CatalogEntry]) -> Report {
    let known: Vec<&str> = reg.models.iter().map(|m| m.id.as_str()).collect();
    let role_ids: Vec<&str> = reg.roles.values().chain(reg.fallback_roles.values()).chain(reg.night_roles.values()).map(String::as_str).collect();
    let by_id: BTreeMap<&str, &CatalogEntry> = catalog.iter().map(|e| (e.id.as_str(), e)).collect();
    let mut new_text = vec![];
    // Chat models the key can call that the registry lacks (catalog data when available).
    for id in api {
        if known.contains(&id.as_str()) || reg.meta.ignored_ids.contains(id) {
            continue;
        }
        let e = by_id.get(id.as_str()).map(|e| (*e).clone()).unwrap_or(CatalogEntry { id: id.clone(), brand: String::new(), capability: "text generation (not in catalog)".into() });
        if e.kind() == Kind::Text {
            new_text.push(e);
        }
    }
    // Catalog chat models not served by /models are skipped: availability is what counts.
    let new_media: Vec<CatalogEntry> = catalog.iter().filter(|e| e.kind() != Kind::Text && !role_ids.contains(&e.id.as_str())).cloned().collect();
    let missing: Vec<String> = known.iter().filter(|id| !api.iter().any(|a| a == *id)).map(|s| s.to_string()).collect();
    let vision_mismatch = reg
        .models
        .iter()
        .filter_map(|m| by_id.get(m.id.as_str()).filter(|e| e.kind() == Kind::Text && e.vision() != m.vision).map(|e| (m.id.clone(), m.vision, e.vision())))
        .collect();
    Report { new_text, new_media, missing, vision_mismatch }
}

fn models_toml() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("models.toml"))
}

pub async fn refresh(base: &str, key: &str, provider: Arc<dyn ql_provider::Provider>, plan: &str, probe: bool, write: bool) -> anyhow::Result<()> {
    let reg = models::registry();
    let api = api_models(base, key).await.map_err(|e| anyhow::anyhow!("/models: {e}"))?;
    let (catalog, cdate) = match get_text(CATALOG_URL).await {
        Ok(md) => (parse_catalog(&md, plan), catalog_date(&md)),
        Err(e) => {
            eprintln!("catalog unavailable ({e}); using /models only");
            (vec![], None)
        }
    };
    println!(
        "registry {} · /models: {} chat models · catalog ({}): {} models{}",
        reg.meta.verified_at,
        api.len(),
        cdate.as_deref().unwrap_or("?"),
        catalog.len(),
        if cli_installed() { " · qwencloud CLI: yes" } else { "" }
    );
    let rep = diff(reg, &api, &catalog);
    if rep.new_text.is_empty() && rep.new_media.is_empty() && rep.missing.is_empty() && rep.vision_mismatch.is_empty() {
        println!("\nRegistry is up to date.");
        return Ok(());
    }
    if !rep.missing.is_empty() {
        println!("\nIn the registry but not offered by /models (retired or renamed?): {}", rep.missing.join(", "));
    }
    for (id, r, c) in &rep.vision_mismatch {
        println!("vision differs for {id}: registry {r}, catalog {c}");
    }
    if !rep.new_media.is_empty() {
        println!("\nMedia models not used by any role (set [roles] in models.toml to use one):");
        for e in &rep.new_media {
            println!("  {:<28} {:<10} {}", e.id, e.brand, e.capability);
        }
    }
    if rep.new_text.is_empty() {
        return Ok(());
    }
    println!("\nNew chat models:");
    let installed = cli_installed();
    let mut entries = vec![];
    for e in &rep.new_text {
        let ctx = if installed { cli_context(&e.id) } else { None };
        let mut note = format!("Added by models refresh {}: {}.", chrono::Local::now().format("%Y-%m-%d"), e.capability);
        if probe {
            let r = crate::doctor::probe_one(provider.clone(), e.id.clone()).await;
            let ok = |o: &Option<String>| o.as_deref().is_some_and(|s| s.starts_with("ok") || s.contains("json ok"));
            note += &format!(
                " Probe: basic {}, reasoning {} chars, tools {}{}.",
                if ok(&r.basic) { "ok" } else { "FAILED" },
                r.reasoning_chars,
                if ok(&r.tool_call) && ok(&r.tool_roundtrip) { "ok" } else { "FAILED" },
                if r.errors.is_empty() { String::new() } else { format!(", errors: {}", r.errors.join("; ").chars().take(160).collect::<String>()) }
            );
        }
        println!("  {:<28} {:<10} {}", e.id, e.brand, e.capability);
        entries.push(entry_toml(e, ctx, &note));
    }
    let block = format!("\n# --- models refresh {} ---\n{}", chrono::Local::now().format("%Y-%m-%d"), entries.join("\n"));
    if !write {
        println!("\nProposed models.toml entries (review; add --write to append):\n{block}");
        if !probe {
            println!("Add --probe to test streaming, reasoning and tool calls first (≈4 small requests per model).");
        }
        return Ok(());
    }
    let path = models_toml().ok_or_else(|| anyhow::anyhow!("no config directory"))?;
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    text += &block;
    Registry::load(&[&text]).map_err(|e| anyhow::anyhow!("generated entries do not parse: {e}"))?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, text)?;
    println!("\nappended {} model(s) to {}", entries.len(), path.display());
    Ok(())
}

/// Fetch the published registry, validate it and save it as `registry.toml`.
pub async fn update(url: &str) -> anyhow::Result<()> {
    let text = get_text(url).await.map_err(|e| anyhow::anyhow!("{url}: {e}{}", if e.contains("404") { " (the repository may not be public yet)" } else { "" }))?;
    let reg = Registry::load(&[&text]).map_err(|e| anyhow::anyhow!("published registry does not parse: {e}"))?;
    let cur = models::registry();
    let dir = crate::config::config_dir().ok_or_else(|| anyhow::anyhow!("no config directory"))?;
    let path = dir.join("registry.toml");
    if reg.meta.verified_at.as_str() <= cur.meta.verified_at.as_str() && path.exists() {
        println!("Already current (published {} · in use {}).", reg.meta.verified_at, cur.meta.verified_at);
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&path, &text)?;
    let added: Vec<&str> = reg.models.iter().filter(|m| cur.lookup(&m.id).is_none()).map(|m| m.id.as_str()).collect();
    println!("Saved registry {} to {} ({} models{}).", reg.meta.verified_at, path.display(), reg.models.len(), if added.is_empty() { String::new() } else { format!("; new: {}", added.join(", ")) });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MD: &str = "# QwenCloud Token Plan Models\n\n> Catalog checked: 2026-11-19. x\n\n## Token Plan Individual (3 models)\n\n| Brand | Model ID | Capability |\n|---|---|---|\n| Qwen | `qwen4-max` | Reasoning, visual understanding, text generation |\n| Zhipu AI | `glm-9` | Reasoning, text generation |\n| Wan | `wan9-video` | Video generation |\n\n## Token Plan Team (1 models)\n\n| Brand | Model ID | Capability |\n|---|---|---|\n| X | `team-only` | Text generation |\n";

    #[test]
    fn catalog_and_diff() {
        let c = parse_catalog(MD, "individual");
        assert_eq!(c.len(), 3);
        assert_eq!(catalog_date(MD).as_deref(), Some("2026-11-19"));
        assert_eq!(c[2].kind(), Kind::Video);
        let reg = Registry::load(&[]).unwrap();
        let mut api: Vec<String> = reg.models.iter().map(|m| m.id.clone()).filter(|id| id != "glm-5.2").collect();
        api.push("glm-9".into());
        let r = diff(&reg, &api, &c);
        assert_eq!(r.new_text.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["glm-9"]);
        assert_eq!(r.new_media.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["wan9-video"]);
        assert_eq!(r.missing, vec!["glm-5.2"]);
        let t = entry_toml(&r.new_text[0], None, "n");
        let reg2 = Registry::load(&[&t]).unwrap();
        let m = reg2.lookup("glm-9").unwrap();
        assert!(!m.vision && m.context == 0 && m.replay_reasoning);
    }
}
