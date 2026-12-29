use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use vexo_protocol::ConfirmMode;

pub const DEFAULT_API_BASE: &str = "https://openrouter.ai/api/v1";
pub const DEFAULT_MODEL: &str = "nvidia/nemotron-3.5-super-vl:free";
pub const DEFAULT_API_KEY_ENV: &str = "OPENROUTER_API_KEY";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub api_base: String,
    pub model: String,
    pub api_key: Option<String>,
    pub api_key_env: String,
    pub auto_update_check: bool,
    pub max_steps: usize,
    pub confirm_mode: ConfirmMode,
    pub search_provider: Option<String>,
    pub search_api_key: Option<String>,
    pub searxng_url: Option<String>,
    pub escalation_model: Option<String>,
    pub vision_mode: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_base: DEFAULT_API_BASE.to_string(),
            model: DEFAULT_MODEL.to_string(),
            api_key: None,
            api_key_env: DEFAULT_API_KEY_ENV.to_string(),
            auto_update_check: true,
            max_steps: 24,
            confirm_mode: ConfirmMode::Auto,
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
        toml::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path()?)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let content = toml::to_string_pretty(self)?;
        fs::write(path, content).with_context(|| format!("failed to write {}", path.display()))?;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(path, perms)?;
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
        if let Some(key) = self.api_key.as_deref() {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        for var in [&self.api_key_env, "VEXO_API_KEY", "OPENAI_API_KEY"] {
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
        self.is_local_endpoint() || self.resolve_api_key().is_some()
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
            "gemini",
            "pixtral",
            "llava",
            "qwen2.5-vl",
            "qwen3-vl",
            "gemma-3",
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
        copy.api_key = self.api_key.as_deref().map(mask_secret);
        copy.search_api_key = self.search_api_key.as_deref().map(mask_secret);
        toml::to_string_pretty(&copy).unwrap_or_default()
    }

    pub fn apply_kv(&mut self, pair: &str) -> Result<()> {
        let (key, value) = pair.split_once('=').context(
            "expected key=value (model, api_base, api_key, api_key_env, auto_update_check, max_steps, confirm_mode, search_provider, search_api_key, searxng_url)",
        )?;
        let key = key.trim();
        let value = value.trim();
        match key {
            "model" => self.model = value.to_string(),
            "api_base" => self.api_base = value.to_string(),
            "api_key" => {
                self.api_key = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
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
                    .with_context(|| "confirm_mode must be auto, all, or none")?;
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
        let cfg = Config {
            api_key: Some("sk-or-v1-supersecret9999".to_string()),
            search_api_key: Some("tvly-secretkey8888".to_string()),
            ..Default::default()
        };
        let shown = cfg.redacted_display();
        assert!(!shown.contains("supersecret"));
        assert!(shown.contains("sk-...9999"));
        assert!(!shown.contains("secretkey"));
        assert!(shown.contains("tvl...8888"));
    }

    #[test]
    fn applies_valid_kv_and_rejects_unknown() {
        let mut cfg = Config::default();
        cfg.apply_kv("model=qwen2.5:7b").unwrap();
        cfg.apply_kv("max_steps=6").unwrap();
        cfg.apply_kv("confirm_mode=all").unwrap();
        cfg.apply_kv("search_provider=tavily").unwrap();
        assert_eq!(cfg.model, "qwen2.5:7b");
        assert_eq!(cfg.max_steps, 6);
        assert_eq!(cfg.confirm_mode, ConfirmMode::All);
        assert_eq!(cfg.search_provider.as_deref(), Some("tavily"));
        assert!(cfg.apply_kv("bogus=1").is_err());
        assert!(cfg.apply_kv("confirm_mode=invalid").is_err());
    }

    #[test]
    fn local_endpoint_needs_no_key() {
        let cfg = Config {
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
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }
}
