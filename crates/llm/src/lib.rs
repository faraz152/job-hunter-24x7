//! Provider-agnostic LLM layer.
//!
//! Two wire protocols cover nearly every provider:
//!
//! * [`anthropic::AnthropicProvider`] — Claude via the native Messages API.
//! * [`openai_compat::OpenAiCompatProvider`] — anything speaking the OpenAI
//!   Chat Completions protocol: OpenAI, Gemini, Ollama, OpenRouter, Groq,
//!   DeepSeek, Mistral, xAI, Together, LM Studio, vLLM, …
//!
//! The rest of jobhunt only sees the [`LlmProvider`] trait and asks for JSON
//! that matches a schema; how each provider enforces that is hidden here.

pub mod anthropic;
mod config;
mod error;
pub mod openai_compat;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub use config::{JsonMode, LlmConfig, ProfileConfig, ProviderKind, build_profile};
pub use error::LlmError;

/// A request for structured output.
#[derive(Debug, Clone)]
pub struct JsonRequest<'a> {
    pub system: &'a str,
    pub user: &'a str,
    /// Short identifier for the schema (used as tool / schema name). `[a-zA-Z0-9_]`.
    pub schema_name: &'a str,
    /// JSON Schema for the expected output object.
    pub schema: &'a Value,
    pub max_tokens: u32,
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    /// Profile name from config (e.g. `"fast"`), for logs.
    fn name(&self) -> &str;
    /// Model id actually sent to the provider; part of the cache key.
    fn model(&self) -> &str;

    /// Return a JSON value that *should* match `req.schema`. Callers validate
    /// with serde; see [`extract`].
    async fn complete_json(&self, req: &JsonRequest<'_>) -> Result<Value, LlmError>;

    /// Plain text completion (cover letters, summaries).
    async fn complete_text(
        &self,
        system: &str,
        user: &str,
        max_tokens: u32,
    ) -> Result<String, LlmError>;
}

/// Ask for JSON and deserialize it into `T`, retrying once with the parse
/// error fed back to the model if the first answer doesn't fit the schema.
pub async fn extract<T: DeserializeOwned>(
    provider: &dyn LlmProvider,
    req: &JsonRequest<'_>,
) -> Result<T, LlmError> {
    let first = provider.complete_json(req).await?;
    match serde_json::from_value::<T>(first.clone()) {
        Ok(v) => Ok(v),
        Err(e) => {
            tracing::debug!(provider = provider.name(), error = %e, "schema mismatch, retrying once");
            let user = format!(
                "{}\n\nYour previous answer did not match the required schema ({e}). \
                 Previous answer: {first}\nReturn only corrected JSON.",
                req.user
            );
            let retry = JsonRequest {
                user: &user,
                ..req.clone()
            };
            let second = provider.complete_json(&retry).await?;
            serde_json::from_value(second).map_err(|e| LlmError::Schema(e.to_string()))
        }
    }
}

/// Stable cache key for (task, model, input) so identical work is never paid for twice.
pub fn cache_key(task: &str, provider: &dyn LlmProvider, input: &str) -> String {
    let mut h = Sha256::new();
    for part in [task, provider.model(), input] {
        h.update(part.as_bytes());
        h.update([0x1f]);
    }
    hex::encode(&h.finalize()[..16])
}

/// Tries providers in order, moving on when one fails with a retryable error
/// (rate limit, network, server error). Auth and schema errors are returned as-is.
pub struct FallbackChain {
    name: String,
    providers: Vec<Box<dyn LlmProvider>>,
}

impl FallbackChain {
    pub fn new(name: impl Into<String>, providers: Vec<Box<dyn LlmProvider>>) -> Self {
        assert!(
            !providers.is_empty(),
            "fallback chain needs at least one provider"
        );
        Self {
            name: name.into(),
            providers,
        }
    }
}

#[async_trait]
impl LlmProvider for FallbackChain {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        self.providers[0].model()
    }

    async fn complete_json(&self, req: &JsonRequest<'_>) -> Result<Value, LlmError> {
        let mut last = None;
        for p in &self.providers {
            match p.complete_json(req).await {
                Ok(v) => return Ok(v),
                Err(e) if e.is_retryable() => {
                    tracing::warn!(provider = p.name(), error = %e, "falling back");
                    last = Some(e);
                }
                Err(e) => return Err(e),
            }
        }
        Err(last.expect("non-empty chain"))
    }

    async fn complete_text(
        &self,
        system: &str,
        user: &str,
        max_tokens: u32,
    ) -> Result<String, LlmError> {
        let mut last = None;
        for p in &self.providers {
            match p.complete_text(system, user, max_tokens).await {
                Ok(v) => return Ok(v),
                Err(e) if e.is_retryable() => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.expect("non-empty chain"))
    }
}

/// Pull a JSON object out of model text: handles ```json fences and leading prose.
pub(crate) fn parse_json_text(text: &str) -> Result<Value, LlmError> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str(t) {
        return Ok(v);
    }
    let unfenced = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim);
    if let Some(Ok(v)) = unfenced.map(serde_json::from_str) {
        return Ok(v);
    }
    match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if b > a => serde_json::from_str(&t[a..=b])
            .map_err(|e| LlmError::Schema(format!("model returned invalid JSON: {e}"))),
        _ => Err(LlmError::Schema("model returned no JSON object".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_and_prose_json() {
        assert_eq!(parse_json_text("{\"a\":1}").unwrap()["a"], 1);
        assert_eq!(parse_json_text("```json\n{\"a\":2}\n```").unwrap()["a"], 2);
        assert_eq!(
            parse_json_text("Sure! Here you go: {\"a\":3} hope that helps").unwrap()["a"],
            3
        );
        assert!(parse_json_text("no json here").is_err());
    }
}
