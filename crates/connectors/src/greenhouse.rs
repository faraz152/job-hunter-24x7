//! Greenhouse public Job Board API (no key). One request per board returns
//! every open job; there is no pagination.

use async_trait::async_trait;
use futures::future::join_all;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Job, Query, SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::{get_json, html_to_text, parse_rfc3339};

pub const DEFAULT_BASE_URL: &str = "https://boards-api.greenhouse.io/v1/boards";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GreenhouseConfig {
    /// Board tokens, e.g. `["stripe", "discord"]` (from `job-boards.greenhouse.io/<token>`).
    pub boards: Vec<String>,
    pub base_url: String,
}

impl Default for GreenhouseConfig {
    fn default() -> Self {
        Self {
            boards: Vec::new(),
            base_url: DEFAULT_BASE_URL.into(),
        }
    }
}

pub struct Greenhouse {
    cfg: GreenhouseConfig,
}

impl Greenhouse {
    pub fn new(cfg: GreenhouseConfig) -> Self {
        Self { cfg }
    }

    async fn board(
        &self,
        ctx: &FetchContext,
        token: &str,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let url = format!("{}/{token}/jobs", self.cfg.base_url.trim_end_matches('/'));
        let resp: Resp = get_json(
            "greenhouse",
            ctx.http.get(url).query(&[("content", "true")]),
        )
        .await?;
        let since = query.since();
        Ok(resp
            .jobs
            .into_iter()
            .filter_map(|j| {
                let posted_at = j
                    .first_published
                    .as_deref()
                    .or(j.updated_at.as_deref())
                    .and_then(parse_rfc3339);
                if posted_at.is_some_and(|p| p < since) {
                    return None;
                }
                let mut job = Job::new(
                    format!("greenhouse:{token}"),
                    j.id.to_string(),
                    j.absolute_url,
                    j.title,
                );
                job.company = j.company_name.or_else(|| Some(token.to_string()));
                job.location = j.location.and_then(|l| l.name);
                job.description = j.content.as_deref().map(html_to_text).unwrap_or_default();
                job.tags = j
                    .departments
                    .into_iter()
                    .filter_map(|d| d.name)
                    .map(|d| d.to_lowercase())
                    .collect();
                job.posted_at = posted_at;
                Some(Fetched::Job(job.finalize()))
            })
            .collect())
    }
}

#[derive(Deserialize)]
struct Resp {
    jobs: Vec<GhJob>,
}

#[derive(Deserialize)]
struct GhJob {
    id: i64,
    title: String,
    absolute_url: String,
    company_name: Option<String>,
    location: Option<Named>,
    content: Option<String>,
    first_published: Option<String>,
    updated_at: Option<String>,
    #[serde(default)]
    departments: Vec<Named>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

#[async_trait]
impl Connector for Greenhouse {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "greenhouse",
            name: "Greenhouse job boards",
            kind: SourceKind::JobBoard,
            homepage: "https://developers.greenhouse.io/job-board.html",
            needs_key: false,
            notes: "Add company board tokens under [sources.greenhouse]. Poll politely (a few times a day).",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        collect_boards("greenhouse", &self.cfg.boards, |b| {
            self.board(ctx, b, query)
        })
        .await
    }
}

/// Fetch several boards concurrently; one bad slug shouldn't sink the others.
pub(crate) async fn collect_boards<'a, F, Fut>(
    source: &'static str,
    boards: &'a [String],
    f: F,
) -> Result<Vec<Fetched>, ConnectorError>
where
    F: Fn(&'a str) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Fetched>, ConnectorError>>,
{
    if boards.is_empty() {
        return Err(ConnectorError::Unexpected(format!(
            "{source}: no boards configured"
        )));
    }
    let results = join_all(boards.iter().map(|b| f(b.as_str()))).await;
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for (board, r) in boards.iter().zip(results) {
        match r {
            Ok(items) => out.extend(items),
            Err(e) => {
                tracing::warn!(source, board, error = %e, "board failed");
                errors.push(format!("{board}: {e}"));
            }
        }
    }
    if out.is_empty() && !errors.is_empty() {
        return Err(ConnectorError::Unexpected(errors.join("; ")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn maps_fields_and_tolerates_bad_board() {
        let server = MockServer::start().await;
        let recent = (chrono::Utc::now() - chrono::Duration::days(2)).to_rfc3339();
        Mock::given(method("GET"))
            .and(path("/acme/jobs"))
            .and(query_param("content", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "jobs": [{
                "id": 7, "title": "Staff Rust Engineer", "absolute_url": "https://job-boards.greenhouse.io/acme/jobs/7",
                "company_name": "Acme", "location": { "name": "Remote - US" },
                "content": "&lt;p&gt;Build &amp;amp; ship&lt;/p&gt;", "first_published": recent,
                "departments": [{ "name": "Engineering" }]
            }], "meta": { "total": 1 } })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/nope/jobs"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let gh = Greenhouse::new(GreenhouseConfig {
            boards: vec!["acme".into(), "nope".into()],
            base_url: server.uri(),
        });
        let ctx = FetchContext::new("jobhunt-test").unwrap();
        let items = gh.fetch(&ctx, &Query::default()).await.unwrap();
        let Fetched::Job(j) = &items[0] else { panic!() };
        assert_eq!(j.source, "greenhouse:acme");
        assert_eq!(j.remote, jobhunt_core::RemoteKind::Remote);
        assert!(j.description.contains("Build & ship"), "{}", j.description);
        assert_eq!(j.tags, vec!["engineering"]);
    }
}
