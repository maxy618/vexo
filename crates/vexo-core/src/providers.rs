#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderProtocol {
    OpenAiCompat,
    GeminiOpenAi,
    AnthropicNative,
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub api_base: &'static str,
    pub api_key_env: &'static str,
    pub fallback_envs: &'static [&'static str],
    pub requires_key: bool,
    pub protocol: ProviderProtocol,
    pub default_model: &'static str,
    pub models: &'static [&'static str],
}

pub const PROVIDERS: &[ProviderSpec] = &[
    ProviderSpec {
        id: "openrouter",
        name: "OpenRouter",
        api_base: "https://openrouter.ai/api/v1",
        api_key_env: "OPENROUTER_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "nvidia/nemotron-3.5-super-vl:free",
        models: &[
            "nvidia/nemotron-3.5-super-vl:free",
            "google/gemini-3.5-flash",
            "anthropic/claude-sonnet-4",
            "openai/gpt-5-mini",
            "deepseek/deepseek-chat-v3-0324",
        ],
    },
    ProviderSpec {
        id: "gemini",
        name: "Google Gemini",
        api_base: "https://generativelanguage.googleapis.com/v1beta/openai",
        api_key_env: "GEMINI_API_KEY",
        fallback_envs: &["GOOGLE_API_KEY"],
        requires_key: true,
        protocol: ProviderProtocol::GeminiOpenAi,
        default_model: "gemini-3.5-flash",
        models: &[
            "gemini-3.5-flash",
            "gemini-3.5-flash-lite",
            "gemini-3.7-flash",
            "gemini-3.8-flash",
            "gemini-4-hydrogen",
            "gemini-4-neon",
            "gemini-4-carbon",
            "gemini-2.5-flash",
            "gemini-2.5-flash-lite",
        ],
    },
    ProviderSpec {
        id: "openai",
        name: "OpenAI",
        api_base: "https://api.openai.com/v1",
        api_key_env: "OPENAI_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "gpt-5-mini",
        models: &["gpt-5-mini", "gpt-5", "gpt-4.1", "gpt-4.1-mini", "o4-mini"],
    },
    ProviderSpec {
        id: "anthropic",
        name: "Anthropic",
        api_base: "https://api.anthropic.com/v1",
        api_key_env: "ANTHROPIC_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::AnthropicNative,
        default_model: "claude-sonnet-4-5",
        models: &[
            "claude-sonnet-4-5",
            "claude-opus-4-1",
            "claude-3-7-sonnet-latest",
            "claude-3-5-haiku-latest",
        ],
    },
    ProviderSpec {
        id: "deepseek",
        name: "DeepSeek",
        api_base: "https://api.deepseek.com/v1",
        api_key_env: "DEEPSEEK_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "deepseek-chat",
        models: &["deepseek-chat", "deepseek-reasoner"],
    },
    ProviderSpec {
        id: "groq",
        name: "Groq",
        api_base: "https://api.groq.com/openai/v1",
        api_key_env: "GROQ_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "qwen/qwen3-32b",
        models: &[
            "qwen/qwen3-32b",
            "llama-3.3-70b-versatile",
            "openai/gpt-oss-120b",
        ],
    },
    ProviderSpec {
        id: "xai",
        name: "xAI (Grok)",
        api_base: "https://api.x.ai/v1",
        api_key_env: "XAI_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "grok-3-mini",
        models: &["grok-3-mini", "grok-3", "grok-code-fast-1"],
    },
    ProviderSpec {
        id: "mistral",
        name: "Mistral",
        api_base: "https://api.mistral.ai/v1",
        api_key_env: "MISTRAL_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "devstral-small-latest",
        models: &[
            "devstral-small-latest",
            "mistral-large-latest",
            "mistral-small-latest",
        ],
    },
    ProviderSpec {
        id: "together",
        name: "Together AI",
        api_base: "https://api.together.xyz/v1",
        api_key_env: "TOGETHER_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "Qwen/Qwen3-235B-A22B-Instruct-2507-tput",
        models: &[
            "Qwen/Qwen3-235B-A22B-Instruct-2507-tput",
            "deepseek-ai/DeepSeek-V3",
            "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8",
        ],
    },
    ProviderSpec {
        id: "fireworks",
        name: "Fireworks AI",
        api_base: "https://api.fireworks.ai/inference/v1",
        api_key_env: "FIREWORKS_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "accounts/fireworks/models/deepseek-v3",
        models: &[
            "accounts/fireworks/models/deepseek-v3",
            "accounts/fireworks/models/qwen3-235b-a22b",
        ],
    },
    ProviderSpec {
        id: "deepinfra",
        name: "DeepInfra",
        api_base: "https://api.deepinfra.com/v1/openai",
        api_key_env: "DEEPINFRA_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "Qwen/Qwen3-235B-A22B",
        models: &["Qwen/Qwen3-235B-A22B", "deepseek-ai/DeepSeek-V3"],
    },
    ProviderSpec {
        id: "cerebras",
        name: "Cerebras",
        api_base: "https://api.cerebras.ai/v1",
        api_key_env: "CEREBRAS_API_KEY",
        fallback_envs: &[],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "qwen-3-235b-a22b",
        models: &["qwen-3-235b-a22b", "llama-3.3-70b"],
    },
    ProviderSpec {
        id: "ollama",
        name: "Ollama (Local)",
        api_base: "http://127.0.0.1:11434/v1",
        api_key_env: "",
        fallback_envs: &[],
        requires_key: false,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "qwen3:8b",
        models: &[
            "qwen3:8b",
            "qwen2.5-coder:7b",
            "gemma3:12b",
            "llama3.2:latest",
        ],
    },
    ProviderSpec {
        id: "lmstudio",
        name: "LM Studio (Local)",
        api_base: "http://127.0.0.1:1234/v1",
        api_key_env: "",
        fallback_envs: &[],
        requires_key: false,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "local-model",
        models: &["local-model"],
    },
    ProviderSpec {
        id: "vllm",
        name: "vLLM (Local)",
        api_base: "http://127.0.0.1:8000/v1",
        api_key_env: "",
        fallback_envs: &[],
        requires_key: false,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "default",
        models: &["default"],
    },
    ProviderSpec {
        id: "custom",
        name: "Custom OpenAI-Compat",
        api_base: "https://api.openai.com/v1",
        api_key_env: "VEXO_API_KEY",
        fallback_envs: &["OPENAI_API_KEY"],
        requires_key: true,
        protocol: ProviderProtocol::OpenAiCompat,
        default_model: "gpt-4.1-mini",
        models: &[],
    },
];

pub fn all_providers() -> &'static [ProviderSpec] {
    PROVIDERS
}

pub fn find_provider(id: &str) -> Option<&'static ProviderSpec> {
    let norm = id.trim().to_ascii_lowercase();
    PROVIDERS
        .iter()
        .find(|p| p.id == norm || p.name.eq_ignore_ascii_case(id.trim()))
}

pub fn infer_provider_from_base(api_base: &str) -> &'static str {
    let lower = api_base.trim().to_ascii_lowercase();
    if lower.contains("openrouter.ai") {
        "openrouter"
    } else if lower.contains("generativelanguage.googleapis.com") {
        "gemini"
    } else if lower.contains("api.anthropic.com") {
        "anthropic"
    } else if lower.contains("api.openai.com") {
        "openai"
    } else if lower.contains("api.deepseek.com") {
        "deepseek"
    } else if lower.contains("api.groq.com") {
        "groq"
    } else if lower.contains("api.x.ai") {
        "xai"
    } else if lower.contains("api.mistral.ai") {
        "mistral"
    } else if lower.contains("api.together.xyz") {
        "together"
    } else if lower.contains("api.fireworks.ai") {
        "fireworks"
    } else if lower.contains("api.deepinfra.com") {
        "deepinfra"
    } else if lower.contains("api.cerebras.ai") {
        "cerebras"
    } else if lower.contains(":11434") {
        "ollama"
    } else if lower.contains(":1234") {
        "lmstudio"
    } else if lower.contains(":8000") {
        "vllm"
    } else {
        "custom"
    }
}

pub fn detect_protocol(provider: &str, api_base: &str) -> ProviderProtocol {
    if let Some(spec) = find_provider(provider) {
        return spec.protocol;
    }
    match infer_provider_from_base(api_base) {
        "gemini" => ProviderProtocol::GeminiOpenAi,
        "anthropic" => ProviderProtocol::AnthropicNative,
        _ => ProviderProtocol::OpenAiCompat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_registry_has_expected_providers_and_protocols() {
        assert!(all_providers().len() >= 16);
        assert_eq!(
            find_provider("gemini").unwrap().protocol,
            ProviderProtocol::GeminiOpenAi
        );
        assert_eq!(
            find_provider("anthropic").unwrap().protocol,
            ProviderProtocol::AnthropicNative
        );
        assert!(!find_provider("ollama").unwrap().requires_key);
        assert_eq!(
            infer_provider_from_base("https://generativelanguage.googleapis.com/v1beta/openai"),
            "gemini"
        );
        assert_eq!(
            detect_protocol("unknown", "https://api.anthropic.com/v1"),
            ProviderProtocol::AnthropicNative
        );
    }
}
