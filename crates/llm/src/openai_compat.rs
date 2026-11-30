//! Any provider that speaks the OpenAI Chat Completions protocol.

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::{JsonMode, JsonRequest, LlmError, LlmProvider, parse_json_text};

pub struct OpenAiCompatProvider {
    pub(crate) name: String,
    pub(crate) http: reqwest::Client,
    pub(crate) base_url: String,
    pub(crate) api_key: Option<String>,
    pub(crate) key_env: String,
    pub(crate) model: String,
    pub(crate) json_mode: JsonMode,
    /// `max_tokens` for most providers; OpenAI's newer models want `max_completion_tokens`.
    pub(crate) max_tokens_field: String,
}

impl OpenAiCompatProvider {
    pub fn new(
        name: impl Into<String>,
        http: reqwest::Client,
        base_url: impl Into<String>,
        api_key: Option<String>,
        model: impl Into<String>,
        json_mode: JsonMode,
    ) -> Self {
        Self {
            name: name.into(),
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            key_env: "OPENAI_API_KEY".into(),
            model: model.into(),
            json_mode,
            max_tokens_field: "max_tokens".into(),
        }
    }

    async fn chat(&self, mut body: Value, max_tokens: u32) -> Result<String, LlmError> {
        body["model"] = json!(self.model);
        body[self.max_tokens_field.as_str()] = json!(max_tokens);
        let mut rb = self
            .http
            .post(format!("{}/chat/completions", self.base_url))
            .json(&body);
        if let Some(key) = &self.api_key {
            rb = rb.bearer_auth(key);
        }
        let resp = rb.send().await?;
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
        v["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| LlmError::Schema(format!("no message content in response: {v}")))
    }
}

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn model(&self) -> &str {
        &self.model
    }

    async fn complete_json(&self, req: &JsonRequest<'_>) -> Result<Value, LlmError> {
        // Providers without native schema enforcement still get the schema in
        // the prompt, and the result is validated by the caller either way.
        let system = match self.json_mode {
            JsonMode::Schema => req.system.to_string(),
            JsonMode::Object | JsonMode::Prompt => format!(
                "{}\n\nRespond with a single JSON object matching this JSON Schema, and nothing else:\n{}",
                req.system, req.schema
            ),
        };
        let mut body = json!({
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": req.user },
            ],
        });
        match self.json_mode {
            JsonMode::Schema => {
                body["response_format"] = json!({
                    "type": "json_schema",
                    "json_schema": { "name": req.schema_name, "schema": req.schema, "strict": false },
                });
            }
            JsonMode::Object => body["response_format"] = json!({ "type": "json_object" }),
            JsonMode::Prompt => {}
        }
        let text = self.chat(body, req.max_tokens).await?;
        parse_json_text(&text)
    }

    async fn complete_text(
        &self,
        system: &str,
        user: &str,
        max_tokens: u32,
    ) -> Result<String, LlmError> {
        let body = json!({
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user },
            ],
        });
        self.chat(body, max_tokens).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn reply(content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "message": { "role": "assistant", "content": content } }]
        }))
    }

    #[tokio::test]
    async fn schema_mode_sends_response_format() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer k"))
            .and(body_partial_json(
                json!({ "response_format": { "type": "json_schema" }, "max_tokens": 50 }),
            ))
            .respond_with(reply("{\"title\":\"Rust Dev\"}"))
            .mount(&server)
            .await;
        let p = OpenAiCompatProvider::new(
            "t",
            reqwest::Client::new(),
            server.uri(),
            Some("k".into()),
            "m",
            JsonMode::Schema,
        );
        let schema = json!({ "type": "object" });
        let req = JsonRequest {
            system: "s",
            user: "u",
            schema_name: "job",
            schema: &schema,
            max_tokens: 50,
        };
        assert_eq!(p.complete_json(&req).await.unwrap()["title"], "Rust Dev");
    }

    #[tokio::test]
    async fn prompt_mode_without_key_parses_fenced_json() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply("```json\n{\"ok\":true}\n```"))
            .mount(&server)
            .await;
        let p = OpenAiCompatProvider::new(
            "local",
            reqwest::Client::new(),
            server.uri(),
            None,
            "llama",
            JsonMode::Prompt,
        );
        let schema = json!({ "type": "object" });
        let req = JsonRequest {
            system: "s",
            user: "u",
            schema_name: "x",
            schema: &schema,
            max_tokens: 50,
        };
        assert_eq!(p.complete_json(&req).await.unwrap()["ok"], true);
    }
}
