//! Ashby public Posting API (no key).

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Job, Query, RemoteKind, Salary, SalaryPeriod,
    SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::greenhouse::collect_boards;
use crate::{get_json, parse_rfc3339};

pub const DEFAULT_BASE_URL: &str = "https://api.ashbyhq.com/posting-api/job-board";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AshbyConfig {
    /// Org slugs from `jobs.ashbyhq.com/<org>`.
    pub orgs: Vec<String>,
    pub base_url: String,
}

impl Default for AshbyConfig {
    fn default() -> Self {
        Self {
            orgs: Vec::new(),
            base_url: DEFAULT_BASE_URL.into(),
        }
    }
}

pub struct Ashby {
    cfg: AshbyConfig,
}

impl Ashby {
    pub fn new(cfg: AshbyConfig) -> Self {
        Self { cfg }
    }

    async fn org(
        &self,
        ctx: &FetchContext,
        org: &str,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let url = format!("{}/{org}", self.cfg.base_url.trim_end_matches('/'));
        let resp: Resp = get_json(
            "ashby",
            ctx.http.get(url).query(&[("includeCompensation", "true")]),
        )
        .await?;
        let since = query.since();
        Ok(resp
            .jobs
            .into_iter()
            .filter(|j| j.is_listed.unwrap_or(true))
            .filter_map(|j| {
                let posted_at = j.published_at.as_deref().and_then(parse_rfc3339);
                if posted_at.is_some_and(|d| d < since) {
                    return None;
                }
                let mut job = Job::new(format!("ashby:{org}"), j.id, j.job_url, j.title);
                job.company = Some(org.to_string());
                job.location = j.location;
                job.remote = match (j.is_remote, j.workplace_type.as_deref()) {
                    (_, Some("Hybrid")) => RemoteKind::Hybrid,
                    (Some(true), _) | (_, Some("Remote")) => RemoteKind::Remote,
                    (_, Some("OnSite")) => RemoteKind::Onsite,
                    _ => RemoteKind::Unknown,
                };
                job.salary = j.compensation.and_then(|c| {
                    c.summary_components
                        .into_iter()
                        .find(|s| s.compensation_type.as_deref() == Some("Salary"))
                        .map(|s| Salary {
                            min: s.min_value,
                            max: s.max_value,
                            currency: s.currency_code,
                            period: match s.interval.as_deref() {
                                Some(i) if i.contains("HOUR") => SalaryPeriod::Hour,
                                Some(i) if i.contains("MONTH") => SalaryPeriod::Month,
                                _ => SalaryPeriod::Year,
                            },
                        })
                });
                job.description = j.description_plain.unwrap_or_default();
                job.tags = [j.department, j.team, j.employment_type]
                    .into_iter()
                    .flatten()
                    .map(|t| t.to_lowercase())
                    .collect();
                job.posted_at = posted_at;
                Some(Fetched::Job(job.finalize()))
            })
            .collect())
    }
}

#[derive(Deserialize)]
struct Resp {
    jobs: Vec<AshbyJob>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AshbyJob {
    id: String,
    title: String,
    job_url: String,
    location: Option<String>,
    is_remote: Option<bool>,
    workplace_type: Option<String>,
    is_listed: Option<bool>,
    published_at: Option<String>,
    description_plain: Option<String>,
    department: Option<String>,
    team: Option<String>,
    employment_type: Option<String>,
    compensation: Option<Compensation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Compensation {
    #[serde(default)]
    summary_components: Vec<Component>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Component {
    compensation_type: Option<String>,
    interval: Option<String>,
    currency_code: Option<String>,
    min_value: Option<f64>,
    max_value: Option<f64>,
}

#[async_trait]
impl Connector for Ashby {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "ashby",
            name: "Ashby job boards",
            kind: SourceKind::JobBoard,
            homepage: "https://developers.ashbyhq.com/docs/public-job-posting-api",
            needs_key: false,
            notes: "Add org slugs under [sources.ashby].",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        collect_boards("ashby", &self.cfg.orgs, |o| self.org(ctx, o, query)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn maps_salary_component_and_skips_unlisted() {
        let server = MockServer::start().await;
        let now = chrono::Utc::now().to_rfc3339();
        Mock::given(method("GET"))
            .and(path("/bar"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "apiVersion": "1", "jobs": [
                { "id": "1", "title": "ML Engineer", "jobUrl": "https://jobs.ashbyhq.com/bar/1", "isRemote": true,
                  "isListed": true, "publishedAt": now, "descriptionPlain": "Train models",
                  "compensation": { "summaryComponents": [
                    { "compensationType": "EquityCashValue", "interval": "1 YEAR", "currencyCode": "USD", "minValue": null, "maxValue": null },
                    { "compensationType": "Salary", "interval": "1 YEAR", "currencyCode": "USD", "minValue": 200000, "maxValue": 250000 }
                  ]}},
                { "id": "2", "title": "Hidden", "jobUrl": "https://jobs.ashbyhq.com/bar/2", "isListed": false }
            ]})))
            .mount(&server)
            .await;
        let ashby = Ashby::new(AshbyConfig {
            orgs: vec!["bar".into()],
            base_url: server.uri(),
        });
        let ctx = FetchContext::new("jobhunt-test").unwrap();
        let items = ashby.fetch(&ctx, &Query::default()).await.unwrap();
        assert_eq!(items.len(), 1);
        let Fetched::Job(j) = &items[0] else { panic!() };
        assert_eq!(j.remote, RemoteKind::Remote);
        assert_eq!(j.salary.as_ref().unwrap().max, Some(250_000.0));
    }
}
