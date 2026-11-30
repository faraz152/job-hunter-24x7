//! Arbeitnow job board API (no key; mostly Germany/EU; non-commercial use).

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Job, Query, RemoteKind, SourceInfo,
    SourceKind,
};
use serde::Deserialize;

use crate::{from_epoch_secs, get_json, html_to_text};

pub const DEFAULT_URL: &str = "https://www.arbeitnow.com/api/job-board-api";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArbeitnowConfig {
    pub enabled: bool,
    /// Each page holds up to 300 jobs.
    pub max_pages: u32,
    pub url: String,
}

impl Default for ArbeitnowConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_pages: 2,
            url: DEFAULT_URL.into(),
        }
    }
}

pub struct Arbeitnow {
    cfg: ArbeitnowConfig,
}

impl Arbeitnow {
    pub fn new(cfg: ArbeitnowConfig) -> Self {
        Self { cfg }
    }
}

#[derive(Deserialize)]
struct Resp {
    data: Vec<AnJob>,
    links: Option<Links>,
}

#[derive(Deserialize)]
struct Links {
    next: Option<String>,
}

#[derive(Deserialize)]
struct AnJob {
    slug: String,
    company_name: Option<String>,
    title: String,
    description: Option<String>,
    remote: Option<bool>,
    url: String,
    #[serde(default)]
    tags: Vec<String>,
    location: Option<String>,
    created_at: Option<i64>,
}

#[async_trait]
impl Connector for Arbeitnow {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "arbeitnow",
            name: "Arbeitnow",
            kind: SourceKind::JobBoard,
            homepage: "https://www.arbeitnow.com/blog/job-board-api",
            needs_key: false,
            notes: "Free for non-commercial use; a link back is appreciated.",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let since = query.since();
        let mut out = Vec::new();
        for page in 1..=self.cfg.max_pages.max(1) {
            let resp: Resp = get_json(
                "arbeitnow",
                ctx.http.get(&self.cfg.url).query(&[("page", page)]),
            )
            .await?;
            let mut reached_old = false;
            for j in resp.data {
                let posted_at = j.created_at.and_then(from_epoch_secs);
                if posted_at.is_some_and(|d| d < since) {
                    reached_old = true; // newest first: everything after is older
                    continue;
                }
                let mut job = Job::new("arbeitnow", j.slug, j.url, j.title);
                job.company = j.company_name;
                job.location = j.location;
                job.remote = if j.remote == Some(true) {
                    RemoteKind::Remote
                } else {
                    RemoteKind::Unknown
                };
                job.description = j
                    .description
                    .as_deref()
                    .map(html_to_text)
                    .unwrap_or_default();
                job.tags = j.tags.into_iter().map(|t| t.to_lowercase()).collect();
                job.posted_at = posted_at;
                out.push(Fetched::Job(job.finalize()));
            }
            if reached_old || resp.links.and_then(|l| l.next).is_none() {
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn follows_pages_until_next_is_null() {
        let server = MockServer::start().await;
        let now = chrono::Utc::now().timestamp();
        let job = |slug: &str| json!({ "slug": slug, "title": "Dev", "url": format!("https://arbeitnow.com/{slug}"), "remote": true, "created_at": now });
        Mock::given(method("GET"))
            .and(query_param("page", "1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "data": [job("a")], "links": { "next": "p2" } })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("page", "2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "data": [job("b")], "links": { "next": null } })),
            )
            .mount(&server)
            .await;
        let an = Arbeitnow::new(ArbeitnowConfig {
            url: server.uri(),
            max_pages: 5,
            ..Default::default()
        });
        let ctx = FetchContext::new("jobhunt-test").unwrap();
        assert_eq!(an.fetch(&ctx, &Query::default()).await.unwrap().len(), 2);
    }
}
