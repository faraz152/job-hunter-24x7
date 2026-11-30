//! `[llm]` section of `jobhunt.toml`.
//!
//! ```toml
//! [llm]
//! extract = "fast"        # profile used to turn social posts into jobs
//! match   = "smart"       # profile used for résumé ↔ job matching
//!
//! [llm.profiles.fast]
//! provider = "gemini"     # anthropic | openai | gemini | ollama | openrouter | groq
//!                         # | deepseek | mistral | xai | together | openai_compat
//! model    = "your-model-id"
//! fallback = ["local"]    # optional: tried in order on rate limits / outages
//!
//! [llm.profiles.local]
//! provider = "ollama"
//! model    = "llama3.2"
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::anthropic::{self, AnthropicProvider};
use crate::openai_compat::OpenAiCompatProvider;
use crate::{FallbackChain, LlmError, LlmProvider};

/// How to obtain JSON from an OpenAI-compatible endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsonMode {
    /// `response_format: {type: "json_schema"}` — provider enforces the schema.
    Schema,
    /// `response_format: {type: "json_object"}` + schema in the prompt.
    Object,
    /// Schema in the prompt only (works everywhere, least reliable).
    Prompt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Anthropic,
    Openai,
    Gemini,
    Ollama,
    Openrouter,
    Groq,
    Deepseek,
    Mistral,
    Xai,
    Together,
    /// Any other OpenAI-compatible server; `base_url` is required.
    OpenaiCompat,
}

struct Preset {
    base_url: &'static str,
    key_env: Option<&'static str>,
    json_mode: JsonMode,
    max_tokens_field: &'static str,
}

impl ProviderKind {
    fn preset(self) -> Preset {
        let p = |base_url, key_env, json_mode| Preset {
            base_url,
            key_env,
            json_mode,
            max_tokens_field: "max_tokens",
        };
        match self {
            Self::Anthropic => p(
                anthropic::DEFAULT_BASE_URL,
                Some("ANTHROPIC_API_KEY"),
                JsonMode::Schema,
            ),
            Self::Openai => Preset {
                max_tokens_field: "max_completion_tokens",
                ..p(
                    "https://api.openai.com/v1",
                    Some("OPENAI_API_KEY"),
                    JsonMode::Schema,
                )
            },
            Self::Gemini => p(
                "https://generativelanguage.googleapis.com/v1beta/openai",
                Some("GEMINI_API_KEY"),
                JsonMode::Schema,
            ),
            Self::Ollama => p("http://localhost:11434/v1", None, JsonMode::Schema),
            Self::Openrouter => p(
                "https://openrouter.ai/api/v1",
                Some("OPENROUTER_API_KEY"),
                JsonMode::Schema,
            ),
            Self::Groq => p(
                "https://api.groq.com/openai/v1",
                Some("GROQ_API_KEY"),
                JsonMode::Object,
            ),
            Self::Deepseek => p(
                "https://api.deepseek.com/v1",
                Some("DEEPSEEK_API_KEY"),
                JsonMode::Object,
            ),
            Self::Mistral => p(
                "https://api.mistral.ai/v1",
                Some("MISTRAL_API_KEY"),
                JsonMode::Object,
            ),
            Self::Xai => p("https://api.x.ai/v1", Some("XAI_API_KEY"), JsonMode::Schema),
            Self::Together => p(
                "https://api.together.xyz/v1",
                Some("TOGETHER_API_KEY"),
                JsonMode::Object,
            ),
            Self::OpenaiCompat => p("", None, JsonMode::Prompt),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileConfig {
    pub provider: ProviderKind,
    pub model: String,
    /// Override the provider's default endpoint (proxies, self-hosted, Azure-style gateways).
    pub base_url: Option<String>,
    /// Name of the environment variable holding the key. Keys are never read from the config file.
    pub api_key_env: Option<String>,
    pub json_mode: Option<JsonMode>,
    pub max_tokens_field: Option<String>,
    /// Anthropic only: `low` | `medium` | `high` | `xhigh` | `max`. Use `low`
    /// for bulk extraction to keep cost and latency down.
    pub effort: Option<String>,
    /// Other profile names to try, in order, when this one is rate limited or down.
    #[serde(default)]
    pub fallback: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmConfig {
    /// Profile used for extracting jobs from social posts. Unset = heuristics only.
    pub extract: Option<String>,
    /// Profile used for résumé matching and writing help. Unset = feature disabled.
    #[serde(rename = "match")]
    pub match_: Option<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileConfig>,
}

impl LlmConfig {
    /// Build the named profile including its fallback chain.
    pub fn build(
        &self,
        name: &str,
        http: &reqwest::Client,
    ) -> Result<Box<dyn LlmProvider>, LlmError> {
        let main = self.get(name)?;
        let primary = build_profile(name, main, http)?;
        if main.fallback.is_empty() {
            return Ok(primary);
        }
        let mut chain = vec![primary];
        for fb in &main.fallback {
            if fb == name {
                return Err(LlmError::Config(format!(
                    "profile `{name}` lists itself as a fallback"
                )));
            }
            chain.push(build_profile(fb, self.get(fb)?, http)?);
        }
        Ok(Box::new(FallbackChain::new(name, chain)))
    }

    fn get(&self, name: &str) -> Result<&ProfileConfig, LlmError> {
        self.profiles
            .get(name)
            .ok_or_else(|| LlmError::Config(format!("no [llm.profiles.{name}] section in config")))
    }
}

/// Build a single provider (no fallback) from a profile.
pub fn build_profile(
    name: &str,
    cfg: &ProfileConfig,
    http: &reqwest::Client,
) -> Result<Box<dyn LlmProvider>, LlmError> {
    let preset = cfg.provider.preset();
    let base_url = cfg
        .base_url
        .clone()
        .unwrap_or_else(|| preset.base_url.to_string());
    if base_url.is_empty() {
        return Err(LlmError::Config(format!(
            "profile `{name}`: provider openai_compat requires base_url"
        )));
    }
    let key_env = cfg
        .api_key_env
        .clone()
        .or(preset.key_env.map(str::to_string));
    let api_key = key_env
        .as_deref()
        .and_then(|v| std::env::var(v).ok())
        .filter(|k| !k.trim().is_empty());

    match cfg.provider {
        ProviderKind::Anthropic => {
            let env = key_env.unwrap_or_else(|| "ANTHROPIC_API_KEY".into());
            let key = api_key.ok_or_else(|| LlmError::MissingKey(name.into(), env.clone()))?;
            let mut p = AnthropicProvider::new(name, http.clone(), base_url, key, &cfg.model)
                .with_effort(cfg.effort.clone());
            p.key_env = env;
            Ok(Box::new(p))
        }
        _ => {
            // Local servers (Ollama, LM Studio) need no key; hosted ones do.
            if api_key.is_none()
                && let Some(env) = &key_env
            {
                return Err(LlmError::MissingKey(name.into(), env.clone()));
            }
            let mut p = OpenAiCompatProvider::new(
                name,
                http.clone(),
                base_url,
                api_key,
                &cfg.model,
                cfg.json_mode.unwrap_or(preset.json_mode),
            );
            p.key_env = key_env.unwrap_or_default();
            p.max_tokens_field = cfg
                .max_tokens_field
                .clone()
                .unwrap_or_else(|| preset.max_tokens_field.into());
            Ok(Box::new(p))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_profiles_and_builds_local_without_key() {
        let cfg: LlmConfig = toml::from_str(
            r#"
            extract = "local"
            [profiles.local]
            provider = "ollama"
            model = "llama3.2"
            "#,
        )
        .unwrap();
        let p = cfg.build("local", &reqwest::Client::new()).unwrap();
        assert_eq!(p.model(), "llama3.2");
    }

    #[test]
    fn missing_key_is_reported_with_env_name() {
        let cfg: LlmConfig = toml::from_str(
            r#"
            [profiles.x]
            provider = "openai"
            model = "m"
            api_key_env = "JOBHUNT_TEST_DEFINITELY_UNSET"
            "#,
        )
        .unwrap();
        let err = cfg.build("x", &reqwest::Client::new()).err().unwrap();
        assert!(err.to_string().contains("JOBHUNT_TEST_DEFINITELY_UNSET"));
    }

    #[test]
    fn openai_compat_requires_base_url() {
        let cfg = ProfileConfig {
            provider: ProviderKind::OpenaiCompat,
            model: "m".into(),
            base_url: None,
            api_key_env: None,
            json_mode: None,
            max_tokens_field: None,
            effort: None,
            fallback: vec![],
        };
        assert!(build_profile("c", &cfg, &reqwest::Client::new()).is_err());
    }
}
