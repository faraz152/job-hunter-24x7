//! Claude via the Anthropic Messages API (raw HTTP — there is no official Rust SDK).
//!
//! Structured output uses `output_config.format` (JSON outputs): the response's
//! text block is guaranteed to be valid JSON matching the schema. Forced
//! `tool_choice` is *not* used — current models (Opus 5.5, Sonnet 5.5,
//! Fable 5.1/5.2) reject it with a 400.

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::{JsonRequest, LlmError, LlmProvider};

pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
pub const API_VERSION: &str = "2023-06-01";

pub struct AnthropicProvider {
    pub(crate) name: String,
    pub(crate) http: reqwest::Client,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) key_env: String,
    pub(crate) model: String,
    /// `low` | `medium` | `high` | `xhigh` | `max`. Lower = cheaper, faster.
    pub(crate) effort: Option<String>,
}

impl AnthropicProvider {
    pub fn new(
        name: impl Into<String>,
        http: reqwest::Client,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            key_env: "ANTHROPIC_API_KEY".into(),
            model: model.into(),
            effort: None,
        }
    }

    pub fn with_effort(mut self, effort: Option<String>) -> Self {
        self.effort = effort;
        self
    }

    fn base_body(&self, system: &str, user: &str, max_tokens: u32) -> Value {
        let mut body = json!({
            "model": self.model,
            "max_tokens": max_tokens,
            "system": system,
            "messages": [{ "role": "user", "content": user }],
        });
        if let Some(effort) = &self.effort {
            body["output_config"] = json!({ "effort": effort });
        }
        body
    }

    /// Send a request and return the concatenated text blocks, after checking
    /// that the model finished normally.
    async fn send(&self, body: Value) -> Result<String, LlmError> {
        let resp = self
            .http
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(LlmError::from_status(
                &self.name,
                &self.key_env,
                status,
                text,
            ));
        }
        let v: Value = resp.json().await?;
        match v["stop_reason"].as_str() {
            Some("refusal") => {
                let category = v["stop_details"]["category"]
                    .as_str()
                    .unwrap_or("unspecified");
                return Err(LlmError::Refused {
                    provider: self.name.clone(),
                    category: category.into(),
                });
            }
            Some("max_tokens") => {
                return Err(LlmError::Schema(
                    "output truncated (max_tokens); raise the token budget".into(),
                ));
            }
            _ => {}
        }
        // Thinking blocks may precede the answer; only text blocks carry it.
        let text = v["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        Ok(text)
    }
}

/// Structured outputs require `additionalProperties: false` on every object and
/// reject numeric/string-length constraints. Apply both rules recursively so
/// callers can write ordinary JSON Schema.
pub(crate) fn conform_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "minimum"
                        | "maximum"
                        | "multipleOf"
                        | "minLength"
                        | "maxLength"
                        | "exclusiveMinimum"
                        | "exclusiveMaximum"
                ) {
                    continue;
                }
                out.insert(k.clone(), conform_schema(v));
            }
            let is_object =
                out.get("type").is_some_and(|t| t == "object") || out.contains_key("properties");
            if is_object {
                out.insert("additionalProperties".into(), Value::Bool(false));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(conform_schema).collect()),
        other => other.clone(),
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    async fn complete_json(&self, req: &JsonRequest<'_>) -> Result<Value, LlmError> {
        let mut body = self.base_body(req.system, req.user, req.max_tokens);
        let format = json!({ "type": "json_schema", "schema": conform_schema(req.schema) });
        match body.get_mut("output_config") {
            Some(cfg) => cfg["format"] = format,
            None => body["output_config"] = json!({ "format": format }),
        }
        let text = self.send(body).await?;
        crate::parse_json_text(&text)
    }

    async fn complete_text(
        &self,
        system: &str,
        user: &str,
        max_tokens: u32,
    ) -> Result<String, LlmError> {
        self.send(self.base_body(system, user, max_tokens)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn json_output_roundtrip() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "k"))
            .and(header("anthropic-version", API_VERSION))
            .and(body_partial_json(json!({
                "output_config": { "effort": "low", "format": { "type": "json_schema" } }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "stop_reason": "end_turn",
                "content": [
                    { "type": "thinking", "thinking": "" },
                    { "type": "text", "text": "{\"title\":\"Rust Dev\"}" }
                ]
            })))
            .mount(&server)
            .await;

        let p = AnthropicProvider::new("t", reqwest::Client::new(), server.uri(), "k", "m")
            .with_effort(Some("low".into()));
        let schema = json!({ "type": "object", "properties": { "title": { "type": "string" } } });
        let req = JsonRequest {
            system: "s",
            user: "u",
            schema_name: "job",
            schema: &schema,
            max_tokens: 100,
        };
        assert_eq!(p.complete_json(&req).await.unwrap()["title"], "Rust Dev");
    }

    #[tokio::test]
    async fn refusal_and_rate_limit_are_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "system": "refuse" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "stop_reason": "refusal", "stop_details": { "category": "cyber" }, "content": []
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;

        let p = AnthropicProvider::new("t", reqwest::Client::new(), server.uri(), "k", "m");
        let err = p.complete_text("refuse", "u", 10).await.unwrap_err();
        assert!(matches!(err, LlmError::Refused { .. }), "{err}");
        let err = p.complete_text("s", "u", 10).await.unwrap_err();
        assert!(matches!(err, LlmError::RateLimited(_)));
        assert!(err.is_retryable());
    }

    #[test]
    fn schema_is_closed_and_unsupported_keywords_dropped() {
        let s = json!({
            "type": "object",
            "properties": {
                "n": { "type": "number", "minimum": 0 },
                "items": { "type": "array", "items": { "type": "object", "properties": { "a": { "type": "string", "maxLength": 3 } } } }
            }
        });
        let c = conform_schema(&s);
        assert_eq!(c["additionalProperties"], false);
        assert_eq!(
            c["properties"]["items"]["items"]["additionalProperties"],
            false
        );
        assert!(c["properties"]["n"].get("minimum").is_none());
        assert!(
            c["properties"]["items"]["items"]["properties"]["a"]
                .get("maxLength")
                .is_none()
        );
    }
}
