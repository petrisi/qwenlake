//! Model registry: built-in TOML snapshot merged with a user override file.

use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const BUILTIN: &str = include_str!("../registry.toml");

#[derive(Debug, Clone, Deserialize, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Thinking {
    #[default]
    Toggle,
    Always,
    None,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub context: u64,
    #[serde(default)]
    pub thinking: Thinking,
    /// Extra request fields sent when thinking is enabled.
    #[serde(default)]
    pub thinking_params: Map<String, Value>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default = "yes")]
    pub replay_reasoning: bool,
    /// Accepts images inside tool results (role=tool content parts). When false, qwenlake sends
    /// them in one labelled notice after the batch of results instead.
    #[serde(default = "yes")]
    pub tool_images: bool,
    #[serde(default)]
    pub night_discount: u8,
    #[serde(default)]
    pub notes: String,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Meta {
    #[serde(default)]
    pub verified_at: String,
    #[serde(default)]
    pub night_window_utc: Option<[u32; 2]>,
    #[serde(default)]
    pub night_valid_until: String,
    /// Ids from `/models` that are not models to use directly (routers etc.); `models refresh` skips them.
    #[serde(default)]
    pub ignored_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct RegistryFile {
    #[serde(default)]
    meta: Option<Meta>,
    #[serde(default)]
    model: Vec<toml::Table>,
    #[serde(default)]
    roles: Option<toml::Table>,
}

#[derive(Debug, Clone, Default)]
pub struct Registry {
    pub meta: Meta,
    pub models: Vec<ModelInfo>,
    /// role -> model id
    pub roles: BTreeMap<String, String>,
    pub fallback_roles: BTreeMap<String, String>,
    pub night_roles: BTreeMap<String, String>,
}

impl Registry {
    /// Parse the built-in snapshot, then merge each override TOML (entries merge field-by-field by id).
    pub fn load(overrides: &[&str]) -> Result<Self, String> {
        let mut meta = Meta::default();
        let mut tables: Vec<toml::Table> = vec![];
        let mut roles = toml::Table::new();
        for (i, src) in std::iter::once(BUILTIN).chain(overrides.iter().copied()).enumerate() {
            let f: RegistryFile = toml::from_str(src).map_err(|e| format!("registry source {i}: {e}"))?;
            if let Some(m) = f.meta {
                meta = m;
            }
            for t in f.model {
                let id = t.get("id").and_then(|v| v.as_str()).ok_or(format!("registry source {i}: model without id"))?.to_string();
                match tables.iter_mut().find(|x| x.get("id").and_then(|v| v.as_str()) == Some(&id)) {
                    Some(existing) => existing.extend(t),
                    None => tables.push(t),
                }
            }
            if let Some(r) = f.roles {
                merge_deep(&mut roles, r);
            }
        }
        let models = tables
            .into_iter()
            .map(|t| toml::Value::Table(t).try_into::<ModelInfo>().map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let flat = |t: Option<&toml::Value>| -> BTreeMap<String, String> {
            t.and_then(|v| v.as_table())
                .map(|t| t.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
                .unwrap_or_default()
        };
        Ok(Self {
            meta,
            models,
            roles: flat(Some(&toml::Value::Table(roles.clone()))),
            fallback_roles: flat(roles.get("fallback")),
            night_roles: flat(roles.get("night")),
        })
    }

    pub fn lookup(&self, id: &str) -> Option<&ModelInfo> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn is_night(&self, hour_utc: u32) -> bool {
        let [s, e] = self.meta.night_window_utc.unwrap_or([14, 24]);
        if s <= e { hour_utc >= s && hour_utc < e } else { hour_utc >= s || hour_utc < e }
    }

    /// Model for a role, honoring `[roles.night]` overrides during the night window.
    pub fn role(&self, role: &str, hour_utc: u32) -> Option<&str> {
        if self.is_night(hour_utc) {
            if let Some(m) = self.night_roles.get(role) {
                return Some(m);
            }
        }
        self.roles.get(role).map(String::as_str)
    }

    /// Request extras for enabling thinking with optional effort.
    pub fn thinking_extra(&self, id: &str, effort: Option<&str>) -> Map<String, Value> {
        let mut m = self.lookup(id).map(|i| i.thinking_params.clone()).unwrap_or_default();
        if let (Some(e), Some(info)) = (effort, self.lookup(id)) {
            if info.efforts.iter().any(|x| x == e) {
                m.insert("reasoning_effort".into(), Value::String(e.into()));
            }
        }
        m
    }
}

fn merge_deep(dst: &mut toml::Table, src: toml::Table) {
    for (k, v) in src {
        match (dst.get_mut(&k), v) {
            (Some(toml::Value::Table(d)), toml::Value::Table(s)) => merge_deep(d, s),
            (_, v) => {
                dst.insert(k, v);
            }
        }
    }
}

static GLOBAL: OnceLock<Registry> = OnceLock::new();

/// Install the process-wide registry (call once at startup). Falls back to the built-in snapshot.
pub fn init(reg: Registry) {
    let _ = GLOBAL.set(reg);
}

pub fn registry() -> &'static Registry {
    GLOBAL.get_or_init(|| Registry::load(&[]).expect("built-in registry must parse"))
}

pub fn lookup(id: &str) -> Option<&'static ModelInfo> {
    registry().lookup(id)
}

pub fn is_night_utc(hour_utc: u32) -> bool {
    registry().is_night(hour_utc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_parses_and_roles_resolve() {
        let r = Registry::load(&[]).unwrap();
        assert!(r.lookup("qwen4-max").unwrap().vision);
        assert_eq!(r.role("main", 3), Some("qwen4-max"));
        assert_eq!(r.fallback_roles.get("deep_think").map(String::as_str), Some("deepseek-v4-pro-0813"));
        assert!(r.is_night(14) && r.is_night(23) && !r.is_night(0) && !r.is_night(13));
    }

    #[test]
    fn overrides_merge_by_id_and_night_roles() {
        let user = r#"
            [[model]]
            id = "qwen4-max"
            night_discount = 10
            [[model]]
            id = "my-new-model"
            vision = false
            [roles.night]
            deep_think = "deepseek-v4-pro-0813"
        "#;
        let r = Registry::load(&[user]).unwrap();
        let q = r.lookup("qwen4-max").unwrap();
        assert_eq!(q.night_discount, 10);
        assert!(q.vision, "unspecified fields keep built-in values");
        assert!(r.lookup("my-new-model").is_some());
        assert_eq!(r.role("deep_think", 15), Some("deepseek-v4-pro-0813"));
        assert_eq!(r.role("deep_think", 3), Some("qwen4-max"));
        assert_eq!(r.role("main", 15), Some("qwen4-max"));
    }

    #[test]
    fn effort_only_when_supported() {
        let r = Registry::load(&[]).unwrap();
        assert!(r.thinking_extra("qwen4-max", Some("xhigh")).contains_key("reasoning_effort"));
        assert!(!r.thinking_extra("qwen4-max", Some("medium")).contains_key("reasoning_effort"));
    }
}
