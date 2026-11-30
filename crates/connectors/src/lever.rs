//! Lever public Postings API (no key).

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Job, Query, RemoteKind, Salary, SalaryPeriod,
    SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::greenhouse::collect_boards;
use crate::{from_epoch_millis, get_json};

pub const DEFAULT_BASE_URL: &str = "https://api.lever.co/v0/postings";
pub const EU_BASE_URL: &str = "https://api.eu.lever.co/v0/postings";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LeverConfig {
    /// Company slugs from `jobs.lever.co/<slug>`.
    pub companies: Vec<String>,
    /// Slugs hosted on Lever's EU instance (`jobs.eu.lever.co/<slug>`).
    pub eu_companies: Vec<String>,
    pub base_url: String,
    pub eu_base_url: String,
}

impl Default for LeverConfig {
    fn default() -> Self {
        Self {
            companies: Vec::new(),
            eu_companies: Vec::new(),
            base_url: DEFAULT_BASE_URL.into(),
            eu_base_url: EU_BASE_URL.into(),
        }
    }
}

pub struct Lever {
    cfg: LeverConfig,
    all: Vec<String>,
}

impl Lever {
    pub fn new(cfg: LeverConfig) -> Self {
        let all = cfg
            .companies
            .iter()
            .chain(&cfg.eu_companies)
            .cloned()
            .collect();
        Self { cfg, all }
    }

    async fn company(
        &self,
        ctx: &FetchContext,
        slug: &str,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let base = if self.cfg.eu_companies.iter().any(|c| c == slug) {
            &self.cfg.eu_base_url
        } else {
            &self.cfg.base_url
        };
        let url = format!("{}/{slug}", base.trim_end_matches('/'));
        let postings: Vec<Posting> =
            get_json("lever", ctx.http.get(url).query(&[("mode", "json")])).await?;
        let since = query.since();
        Ok(postings
            .into_iter()
            .filter_map(|p| {
                let posted_at = p.created_at.and_then(from_epoch_millis);
                if posted_at.is_some_and(|d| d < since) {
                    return None;
                }
                let mut job = Job::new(format!("lever:{slug}"), p.id, p.hosted_url, p.text);
                job.company = Some(slug.to_string());
                job.location = p.categories.as_ref().and_then(|c| c.location.clone());
                job.remote = match p.workplace_type.as_deref() {
                    Some("remote") => RemoteKind::Remote,
                    Some("hybrid") => RemoteKind::Hybrid,
                    Some("onsite" | "on-site") => RemoteKind::Onsite,
                    _ => RemoteKind::Unknown,
                };
                job.salary = p.salary_range.map(|s| Salary {
                    min: s.min,
                    max: s.max,
                    currency: s.currency,
                    period: match s.interval.as_deref() {
                        Some(i) if i.contains("hour") => SalaryPeriod::Hour,
                        Some(i) if i.contains("month") => SalaryPeriod::Month,
                        _ => SalaryPeriod::Year,
                    },
                });
                let mut desc = p.description_plain.unwrap_or_default();
                if let Some(extra) = p.additional_plain {
                    desc.push_str("\n\n");
                    desc.push_str(&extra);
                }
                job.description = desc.trim().to_string();
                if let Some(c) = &p.categories {
                    job.tags = [&c.team, &c.department, &c.commitment]
                        .into_iter()
                        .flatten()
                        .map(|t| t.to_lowercase())
                        .collect();
                }
                job.posted_at = posted_at;
                Some(Fetched::Job(job.finalize()))
            })
            .collect())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Posting {
    id: String,
    text: String,
    hosted_url: String,
    created_at: Option<i64>,
    categories: Option<Categories>,
    workplace_type: Option<String>,
    salary_range: Option<SalaryRange>,
    description_plain: Option<String>,
    additional_plain: Option<String>,
}

#[derive(Deserialize)]
struct Categories {
    location: Option<String>,
    team: Option<String>,
    department: Option<String>,
    commitment: Option<String>,
}

#[derive(Deserialize)]
struct SalaryRange {
    min: Option<f64>,
    max: Option<f64>,
    currency: Option<String>,
    interval: Option<String>,
}

#[async_trait]
impl Connector for Lever {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "lever",
            name: "Lever job boards",
            kind: SourceKind::JobBoard,
            homepage: "https://github.com/lever/postings-api",
            needs_key: false,
            notes: "Add company slugs under [sources.lever].",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        collect_boards("lever", &self.all, |c| self.company(ctx, c, query)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn maps_postings() {
        let server = MockServer::start().await;
        let now = chrono::Utc::now().timestamp_millis();
        Mock::given(method("GET"))
            .and(path("/foo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
                "id": "abc", "text": "Backend Engineer", "hostedUrl": "https://jobs.lever.co/foo/abc",
                "createdAt": now, "workplaceType": "hybrid",
                "categories": { "location": "Berlin", "team": "Platform", "commitment": "Full-time" },
                "salaryRange": { "min": 70000, "max": 90000, "currency": "EUR", "interval": "per-year-salary" },
                "descriptionPlain": "Work on APIs."
            }])))
            .mount(&server)
            .await;
        let lever = Lever::new(LeverConfig {
            companies: vec!["foo".into()],
            base_url: server.uri(),
            ..Default::default()
        });
        let ctx = FetchContext::new("jobhunt-test").unwrap();
        let items = lever.fetch(&ctx, &Query::default()).await.unwrap();
        let Fetched::Job(j) = &items[0] else { panic!() };
        assert_eq!(j.remote, RemoteKind::Hybrid);
        assert_eq!(j.salary.as_ref().unwrap().currency.as_deref(), Some("EUR"));
        assert_eq!(j.tags, vec!["platform", "full-time"]);
    }
}
