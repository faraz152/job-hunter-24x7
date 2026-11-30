//! Adzuna search API (free key from developer.adzuna.com).
//!
//! Terms: every listing shown must carry an "Adzuna" attribution linked to
//! Adzuna. Personal job search is fine; commercial use needs a licence.

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Job, Query, Salary, SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::{env_secret, get_json, parse_rfc3339};

pub const DEFAULT_BASE_URL: &str = "https://api.adzuna.com/v1/api/jobs";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AdzunaConfig {
    /// Two-letter country codes, e.g. `["gb", "us", "de"]`.
    pub countries: Vec<String>,
    pub app_id_env: String,
    pub app_key_env: String,
    pub results_per_page: u32,
    pub base_url: String,
}

impl Default for AdzunaConfig {
    fn default() -> Self {
        Self {
            countries: vec!["us".into()],
            app_id_env: "ADZUNA_APP_ID".into(),
            app_key_env: "ADZUNA_APP_KEY".into(),
            results_per_page: 50,
            base_url: DEFAULT_BASE_URL.into(),
        }
    }
}

pub struct Adzuna {
    cfg: AdzunaConfig,
}

impl Adzuna {
    pub fn new(cfg: AdzunaConfig) -> Self {
        Self { cfg }
    }
}

#[derive(Deserialize)]
struct Resp {
    results: Vec<AzJob>,
}

#[derive(Deserialize)]
struct AzJob {
    id: String,
    title: String,
    redirect_url: String,
    description: Option<String>,
    created: Option<String>,
    company: Option<Display>,
    location: Option<Display>,
    salary_min: Option<f64>,
    salary_max: Option<f64>,
    #[serde(default)]
    salary_is_predicted: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Display {
    display_name: Option<String>,
}

#[async_trait]
impl Connector for Adzuna {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "adzuna",
            name: "Adzuna",
            kind: SourceKind::JobBoard,
            homepage: "https://developer.adzuna.com",
            needs_key: true,
            notes: "Needs ADZUNA_APP_ID / ADZUNA_APP_KEY. Show an 'Adzuna' attribution link on listings.",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let app_id = env_secret("adzuna", &self.cfg.app_id_env)?;
        let app_key = env_secret("adzuna", &self.cfg.app_key_env)?;
        let base = self.cfg.base_url.trim_end_matches('/');
        let mut out = Vec::new();
        for country in &self.cfg.countries {
            let mut params = vec![
                ("app_id", app_id.clone()),
                ("app_key", app_key.clone()),
                ("results_per_page", self.cfg.results_per_page.to_string()),
                ("max_days_old", query.since_days.to_string()),
                ("sort_by", "date".into()),
            ];
            if !query.keywords.is_empty() {
                params.push(("what", query.keywords_joined()));
            }
            if let Some(loc) = &query.location {
                params.push(("where", loc.clone()));
            }
            let resp: Resp = get_json(
                "adzuna",
                ctx.http
                    .get(format!("{base}/{country}/search/1"))
                    .query(&params),
            )
            .await?;
            for j in resp.results {
                let mut job = Job::new(format!("adzuna:{country}"), j.id, j.redirect_url, j.title);
                job.company = j.company.and_then(|c| c.display_name);
                job.location = j.location.and_then(|l| l.display_name);
                // Adzuna sometimes estimates salaries; only keep stated ones.
                let predicted = matches!(
                    j.salary_is_predicted
                        .as_ref()
                        .map(|v| v.to_string())
                        .as_deref(),
                    Some("1" | "\"1\"" | "true")
                );
                if !predicted && (j.salary_min.is_some() || j.salary_max.is_some()) {
                    job.salary = Some(Salary {
                        min: j.salary_min,
                        max: j.salary_max,
                        currency: None,
                        period: Default::default(),
                    });
                }
                job.description = j.description.unwrap_or_default();
                job.posted_at = j.created.as_deref().and_then(parse_rfc3339);
                job.tags.push("via:adzuna".into());
                out.push(Fetched::Job(job.finalize()));
            }
        }
        Ok(out)
    }
}
