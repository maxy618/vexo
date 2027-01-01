use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use vexo_protocol::{ConfirmMode, EffortLevel, canonical_theme_name};

use crate::providers::{ProviderSpec, find_provider, infer_provider_from_base};

pub const DEFAULT_API_BASE: &str = "https://openrouter.ai/api/v1";
pub const DEFAULT_MODEL: &str = "nvidia/nemotron-3.5-super-vl:free";
pub const DEFAULT_API_KEY_ENV: &str = "OPENROUTER_API_KEY";
pub const DEFAULT_PROVIDER: &str = "openrouter";
pub const DEFAULT_THEME: &str = "aurora";

fn default_provider() -> String {
    DEFAULT_PROVIDER.to_string()
}

fn default_api_base() -> String {
    DEFAULT_API_BASE.to_string()
}

fn default_model() -> String {
    DEFAULT_MODEL.to_string()
}

fn default_api_key_env() -> String {
    DEFAULT_API_KEY_ENV.to_string()
}

fn default_auto_update() -> bool {
    true
}

fn default_max_steps() -> usize {
    64
}

fn default_confirm_mode() -> ConfirmMode {
    ConfirmMode::Auto
}

fn default_effort() -> EffortLevel {
    EffortLevel::Medium
}

fn default_theme() -> String {
    DEFAULT_THEME.to_string()
}

fn default_vision_mode() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default = "default_api_base")]
    pub api_base: String,
    #[serde(default = "default_model")]
    pub model: String,
    pub api_key: Option<String>,
    #[serde(default = "default_api_key_env")]
    pub api_key_env: String,
    #[serde(default)]
    pub provider_keys: BTreeMap<String, String>,
    #[serde(default = "default_auto_update")]
    pub auto_update_check: bool,
    #[serde(default = "default_max_steps")]
    pub max_steps: usize,
    #[serde(default = "default_confirm_mode")]
    pub confirm_mode: ConfirmMode,
    #[serde(default = "default_effort")]
    pub effort: EffortLevel,
    #[serde(default = "default_theme")]
    pub theme: String,
    pub search_provider: Option<String>,
    pub search_api_key: Option<String>,
    pub searxng_url: Option<String>,
    pub escalation_model: Option<String>,
    #[serde(default = "default_vision_mode")]
    pub vision_mode: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: DEFAULT_PROVIDER.to_string(),
            api_base: DEFAULT_API_BASE.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key: None,
            api_key_env: DEFAULT_API_KEY_ENV.to_string(),
            provider_keys: BTreeMap::new(),
            auto_update_check: true,
            max_steps: 64,
            confirm_mode: ConfirmMode::Auto,
            effort: EffortLevel::Medium,
            theme: DEFAULT_THEME.to_string(),
            search_provider: None,
            search_api_key: None,
            searxng_url: None,
            escalation_model: None,
            vision_mode: "auto".to_string(),
        }
    }
}

impl Config {
    pub fn path() -> Result<PathBuf> {
        let base = dirs::config_dir()
            .context("cannot locate user config directory")?
            .join("vexo");
        Ok(base.join("config.toml"))
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&Self::path()?)
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let mut cfg: Self =
            toml::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))?;
        cfg.normalize_provider();
        Ok(cfg)
    }

    pub fn normalize_provider(&mut self) {
        if self.provider.trim().is_empty() {
            self.provider = infer_provider_from_base(&self.api_base).to_string();
        }
        if let Some(legacy) = self.api_key.take() {
            let trimmed = legacy.trim();
            if !trimmed.is_empty() && !self.provider_keys.contains_key(&self.provider) {
                self.provider_keys
                    .insert(self.provider.clone(), trimmed.to_string());
            }
        }
        if let Some(spec) = find_provider(&self.provider) {
            if self.provider == DEFAULT_PROVIDER
                && self.api_base != DEFAULT_API_BASE
                && let Some(inferred) = find_provider(infer_provider_from_base(&self.api_base))
                && inferred.id != DEFAULT_PROVIDER
            {
                self.provider = inferred.id.to_string();
            }
            let _ = spec;
        }
    }

    pub fn active_provider(&self) -> &'static ProviderSpec {
        find_provider(&self.provider).unwrap_or(&crate::providers::PROVIDERS[0])
    }

    pub fn switch_provider(&mut self, id: &str) -> Result<()> {
        let spec = find_provider(id).with_context(|| format!("unknown provider: {id}"))?;
        if let Some(legacy) = self.api_key.take() {
            let trimmed = legacy.trim();
            if !trimmed.is_empty() && !self.provider_keys.contains_key(&self.provider) {
                self.provider_keys
                    .insert(self.provider.clone(), trimmed.to_string());
            }
        }
        let changed = self.provider != spec.id;
        self.provider = spec.id.to_string();
        self.api_base = spec.api_base.to_string();
        self.api_key_env = if spec.api_key_env.is_empty() {
            "VEXO_API_KEY".to_string()
        } else {
            spec.api_key_env.to_string()
        };
        if changed {
            self.model = spec.default_model.to_string();
        }
        Ok(())
    }

    pub fn set_active_api_key(&mut self, key: Option<String>) {
        let clean = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        match clean {
            Some(k) => {
                self.provider_keys.insert(self.provider.clone(), k);
            }
            None => {
                self.provider_keys.remove(&self.provider);
            }
        }
    }

    pub fn active_api_key_stored(&self) -> Option<&str> {
        self.provider_keys
            .get(&self.provider)
            .map(String::as_str)
            .filter(|k| !k.trim().is_empty())
            .or_else(|| {
                if self.provider == infer_provider_from_base(&self.api_base) {
                    self.api_key
                        .as_deref()
                        .map(str::trim)
                        .filter(|k| !k.is_empty())
                } else {
                    None
                }
            })
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path()?)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let content = toml::to_string_pretty(self)?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let tmp = parent.join(format!(
            ".config-vexo-{}-{}.tmp",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("failed to create {}", tmp.display()))?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        let mut perms = f.metadata()?.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(&tmp, perms)?;
        drop(f);
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(err).with_context(|| format!("failed to write {}", path.display()));
        }
        Ok(())
    }

    pub fn is_local_endpoint(&self) -> bool {
        let lower = self.api_base.to_ascii_lowercase();
        lower.contains("localhost")
            || lower.contains("127.0.0.1")
            || lower.contains("[::1]")
            || lower.contains("0.0.0.0")
    }

    pub fn resolve_api_key(&self) -> Option<String> {
        let spec = self.active_provider();
        if !spec.requires_key && !self.provider_keys.contains_key(&self.provider) {
            if let Some(k) = self.provider_keys.get(&self.provider) {
                let trimmed = k.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
            return None;
        }
        if let Some(legacy) = self.active_api_key_stored() {
            let trimmed = legacy.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        let mut env_vars: Vec<&str> = Vec::new();
        if !self.api_key_env.is_empty() {
            env_vars.push(self.api_key_env.as_str());
        }
        if !spec.api_key_env.is_empty() && !env_vars.contains(&spec.api_key_env) {
            env_vars.push(spec.api_key_env);
        }
        for f in spec.fallback_envs {
            if !env_vars.contains(f) {
                env_vars.push(f);
            }
        }
        if matches!(spec.id, "openai" | "custom") && !env_vars.contains(&"OPENAI_API_KEY") {
            env_vars.push("OPENAI_API_KEY");
        }
        if !env_vars.contains(&"VEXO_API_KEY") {
            env_vars.push("VEXO_API_KEY");
        }
        for var in env_vars {
            if var.is_empty() {
                continue;
            }
            if let Ok(val) = std::env::var(var) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    }

    pub fn has_required_credentials(&self) -> bool {
        self.is_local_endpoint()
            || !self.active_provider().requires_key
            || self.resolve_api_key().is_some()
    }

    pub fn supports_vision(&self, active_model: &str) -> bool {
        match self.vision_mode.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "1" | "yes" => return true,
            "off" | "false" | "0" | "no" => return false,
            _ => {}
        }
        let lower = active_model.to_ascii_lowercase();
        let cues = [
            "-vl",
            "vision",
            "gpt-4o",
            "gpt-4.1",
            "gpt-5",
            "claude-3",
            "claude-4",
            "claude-sonnet",
            "claude-opus",
            "claude-haiku",
            "gemini",
            "pixtral",
            "llava",
            "qwen2.5-vl",
            "qwen3-vl",
            "gemma-3",
            "gemma3",
            "gemma-4",
            "llama-4",
        ];
        cues.iter().any(|c| lower.contains(c))
    }

    pub fn resolve_search_api_key(&self) -> Option<String> {
        if let Some(key) = self.search_api_key.as_deref() {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        for var in ["TAVILY_API_KEY", "BRAVE_API_KEY", "EXA_API_KEY"] {
            if let Ok(val) = std::env::var(var) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    }

    pub fn redacted_display(&self) -> String {
        let mut copy = self.clone();
        copy.api_key = copy.api_key.as_deref().map(mask_secret);
        copy.search_api_key = copy.search_api_key.as_deref().map(mask_secret);
        for val in copy.provider_keys.values_mut() {
            *val = mask_secret(val);
        }
        toml::to_string_pretty(&copy).unwrap_or_default()
    }

    pub fn apply_kv(&mut self, pair: &str) -> Result<()> {
        let (key, value) = pair.split_once('=').context(
            "expected key=value (provider, model, api_base, api_key, api_key_env, auto_update_check, max_steps, confirm_mode, effort, theme, search_provider, search_api_key, searxng_url)",
        )?;
        let key = key.trim();
        let value = value.trim();
        match key {
            "provider" => self.switch_provider(value)?,
            "model" => self.model = value.to_string(),
            "api_base" => self.api_base = value.to_string(),
            "api_key" => self.set_active_api_key(if value.is_empty() {
                None
            } else {
                Some(value.to_string())
            }),
            "api_key_env" => self.api_key_env = value.to_string(),
            "auto_update_check" => {
                self.auto_update_check = match value.to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" | "on" => true,
                    "false" | "0" | "no" | "off" => false,
                    _ => anyhow::bail!("auto_update_check must be true or false"),
                };
            }
            "max_steps" => {
                self.max_steps = value.parse().context("max_steps must be an integer")?;
            }
            "confirm_mode" => {
                self.confirm_mode = ConfirmMode::parse(value)
                    .with_context(|| "confirm_mode must be auto, safe/all, or turbo/none")?;
            }
            "effort" => {
                self.effort = EffortLevel::parse(value)
                    .with_context(|| "effort must be off, low, medium, high, or xhigh")?;
            }
            "theme" => {
                let Some(canonical) = canonical_theme_name(value) else {
                    anyhow::bail!(
                        "theme must be one of: {}",
                        vexo_protocol::THEME_NAMES.join(", ")
                    );
                };
                self.theme = canonical.to_string();
            }
            "search_provider" => {
                self.search_provider = if value.is_empty() {
                    None
                } else {
                    Some(value.to_ascii_lowercase())
                };
            }
            "search_api_key" => {
                self.search_api_key = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            "searxng_url" => {
                self.searxng_url = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            "escalation_model" => {
                self.escalation_model = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            "vision_mode" => {
                let norm = value.to_ascii_lowercase();
                if !matches!(norm.as_str(), "auto" | "on" | "off") {
                    anyhow::bail!("vision_mode must be auto, on, or off");
                }
                self.vision_mode = norm;
            }
            _ => anyhow::bail!("unknown config key: {key}"),
        }
        Ok(())
    }
}

pub fn mask_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return "(not set)".to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let prefix: String = chars[..3].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}...{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_secret_without_leaking_body() {
        assert_eq!(mask_secret("sk-or-v1-1234567890abcdef"), "sk-...cdef");
        assert_eq!(mask_secret("short"), "****");
        assert_eq!(mask_secret(""), "(not set)");
    }

    #[test]
    fn redacted_display_hides_raw_keys() {
        let mut cfg = Config {
            api_key: Some("sk-or-v1-supersecret9999".to_string()),
            search_api_key: Some("tvly-secretkey8888".to_string()),
            ..Default::default()
        };
        cfg.provider_keys
            .insert("gemini".to_string(), "AIzaSySuperSecretKey999".to_string());
        let shown = cfg.redacted_display();
        assert!(!shown.contains("supersecret"));
        assert!(shown.contains("sk-...9999"));
        assert!(!shown.contains("secretkey"));
        assert!(shown.contains("tvl...8888"));
        assert!(!shown.contains("SuperSecretKey999"));
        assert!(shown.contains("AIz...y999"));
    }

    #[test]
    fn applies_valid_kv_and_rejects_unknown() {
        let mut cfg = Config::default();
        cfg.apply_kv("model=qwen2.5:7b").unwrap();
        cfg.apply_kv("max_steps=6").unwrap();
        cfg.apply_kv("confirm_mode=safe").unwrap();
        cfg.apply_kv("theme=rose-pine").unwrap();
        assert_eq!(cfg.theme, "rose-pine");
        cfg.apply_kv("theme=mono").unwrap();
        assert_eq!(cfg.theme, "monochrome");
        assert!(cfg.apply_kv("theme=definitely-not-a-theme").is_err());
        cfg.apply_kv("effort=high").unwrap();
        cfg.apply_kv("theme=nord").unwrap();
        cfg.apply_kv("search_provider=tavily").unwrap();
        assert_eq!(cfg.model, "qwen2.5:7b");
        assert_eq!(cfg.max_steps, 6);
        assert_eq!(cfg.confirm_mode, ConfirmMode::All);
        assert_eq!(cfg.effort, EffortLevel::High);
        assert_eq!(cfg.theme, "nord");
        assert_eq!(cfg.search_provider.as_deref(), Some("tavily"));
        assert!(cfg.apply_kv("bogus=1").is_err());
        assert!(cfg.apply_kv("confirm_mode=invalid").is_err());
    }

    #[test]
    fn switching_providers_keeps_separate_keys() {
        let mut cfg = Config::default();
        cfg.switch_provider("gemini").unwrap();
        assert_eq!(cfg.provider, "gemini");
        assert_eq!(
            cfg.api_base,
            "https://generativelanguage.googleapis.com/v1beta/openai"
        );
        cfg.set_active_api_key(Some("gem-key".into()));
        cfg.switch_provider("openai").unwrap();
        cfg.set_active_api_key(Some("oai-key".into()));
        cfg.switch_provider("gemini").unwrap();
        assert_eq!(cfg.resolve_api_key().as_deref(), Some("gem-key"));
    }

    #[test]
    fn local_endpoint_needs_no_key() {
        let cfg = Config {
            provider: "ollama".to_string(),
            api_base: "http://127.0.0.1:11434/v1".to_string(),
            api_key: None,
            ..Default::default()
        };
        assert!(cfg.has_required_credentials());
    }

    #[test]
    fn vision_mode_and_escalation_model_work() {
        let mut cfg = Config::default();
        assert!(cfg.supports_vision("nvidia/nemotron-3.5-super-vl:free"));
        assert!(!cfg.supports_vision("qwen2.5:7b"));
        cfg.apply_kv("vision_mode=on").unwrap();
        assert!(cfg.supports_vision("qwen2.5:7b"));
        cfg.apply_kv("vision_mode=off").unwrap();
        assert!(!cfg.supports_vision("nvidia/nemotron-3.5-super-vl:free"));
        cfg.apply_kv("escalation_model=openai/gpt-4o-mini").unwrap();
        assert_eq!(cfg.escalation_model.as_deref(), Some("openai/gpt-4o-mini"));
        assert!(cfg.apply_kv("vision_mode=bogus").is_err());
    }

    #[test]
    fn roundtrips_config_with_0600_permissions() {
        let dir = std::env::temp_dir().join(format!("vexo-cfg-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let cfg = Config {
            model: "local-model".to_string(),
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(loaded.model, "local-model");
        assert!(
            !fs::read_to_string(&path).unwrap().contains("motion"),
            "motion mode is not a user-facing setting"
        );
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_api_key_is_migrated_and_not_reused_after_provider_switch() {
        let dir = std::env::temp_dir().join(format!("vexo-cfg-key-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(
            &path,
            "provider = \"openrouter\"\napi_base = \"https://openrouter.ai/api/v1\"\napi_key = \"sk-legacy-test\"\n",
        )
        .unwrap();
        let mut cfg = Config::load_from(&path).unwrap();
        assert!(cfg.api_key.is_none());
        assert_eq!(
            cfg.provider_keys.get("openrouter").map(String::as_str),
            Some("sk-legacy-test")
        );
        cfg.switch_provider("gemini").unwrap();
        assert_eq!(cfg.active_api_key_stored(), None);
        cfg.switch_provider("ollama").unwrap();
        assert_eq!(cfg.active_api_key_stored(), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
