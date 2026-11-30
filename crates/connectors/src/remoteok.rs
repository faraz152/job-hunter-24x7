//! Remote OK public API (no key).
//!
//! Terms: you must link back to the Remote OK job URL (followed, not
//! `nofollow`) and name Remote OK as the source. Element `[0]` of the response
//! is a legal notice, not a job.

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Job, Query, RemoteKind, Salary, SourceInfo,
    SourceKind,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{from_epoch_secs, get_json, html_to_text};

pub const DEFAULT_URL: &str = "https://remoteok.com/api";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteOkConfig {
    pub enabled: bool,
    /// Optional tag filter, e.g. `"rust"` or `"dev"`. Falls back to the first query keyword.
    pub tag: Option<String>,
    pub url: String,
}

impl Default for RemoteOkConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            tag: None,
            url: DEFAULT_URL.into(),
        }
    }
}

pub struct RemoteOk {
    cfg: RemoteOkConfig,
}

impl RemoteOk {
    pub fn new(cfg: RemoteOkConfig) -> Self {
        Self { cfg }
    }
}

#[derive(Deserialize)]
struct RokJob {
    id: Value,
    position: Option<String>,
    company: Option<String>,
    location: Option<String>,
    description: Option<String>,
    url: Option<String>,
    epoch: Option<i64>,
    salary_min: Option<f64>,
    salary_max: Option<f64>,
    #[serde(default)]
    tags: Vec<String>,
}

#[async_trait]
impl Connector for RemoteOk {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "remoteok",
            name: "Remote OK",
            kind: SourceKind::JobBoard,
            homepage: "https://remoteok.com",
            needs_key: false,
            notes: "Attribution required: link to the Remote OK URL and name Remote OK as the source.",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let mut req = ctx.http.get(&self.cfg.url);
        if let Some(tag) = self
            .cfg
            .tag
            .clone()
            .or_else(|| query.keywords.first().cloned())
        {
            req = req.query(&[("tag", tag.to_lowercase())]);
        }
        let raw: Vec<Value> = get_json("remoteok", req).await?;
        let since = query.since();
        Ok(raw
            .into_iter()
            .filter(|v| v.get("position").is_some()) // skips the legal-notice element
            .filter_map(|v| serde_json::from_value::<RokJob>(v).ok())
            .filter_map(|j| {
                let posted_at = j.epoch.and_then(from_epoch_secs);
                if posted_at.is_some_and(|d| d < since) {
                    return None;
                }
                let id = match &j.id {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let mut job = Job::new("remoteok", id, j.url?, j.position?);
                job.company = j.company;
                job.location = j.location.filter(|l| !l.is_empty());
                job.remote = RemoteKind::Remote;
                if j.salary_min.unwrap_or(0.0) > 0.0 || j.salary_max.unwrap_or(0.0) > 0.0 {
                    job.salary = Some(Salary {
                        min: j.salary_min.filter(|v| *v > 0.0),
                        max: j.salary_max.filter(|v| *v > 0.0),
                        currency: Some("USD".into()),
                        period: Default::default(),
                    });
                }
                job.description = j
                    .description
                    .as_deref()
                    .map(html_to_text)
                    .unwrap_or_default();
                job.tags = j.tags.into_iter().map(|t| t.to_lowercase()).collect();
                job.posted_at = posted_at;
                Some(Fetched::Job(job.finalize()))
            })
            .take(query.limit.max(1))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn skips_legal_notice() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "legal": "API terms..." },
                { "id": "123", "position": "Rust Dev", "company": "Foo", "url": "https://remoteok.com/remote-jobs/123",
                  "epoch": chrono::Utc::now().timestamp(), "salary_min": 0, "salary_max": 0, "tags": ["Rust"] }
            ])))
            .mount(&server)
            .await;
        let rok = RemoteOk::new(RemoteOkConfig {
            url: server.uri(),
            ..Default::default()
        });
        let ctx = FetchContext::new("jobhunt-test").unwrap();
        let items = rok.fetch(&ctx, &Query::default()).await.unwrap();
        assert_eq!(items.len(), 1);
        let Fetched::Job(j) = &items[0] else { panic!() };
        assert!(j.salary.is_none(), "zero salary means unknown");
        assert_eq!(j.tags, vec!["rust"]);
    }
}
