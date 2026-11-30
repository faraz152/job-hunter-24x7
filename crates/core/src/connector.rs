use async_trait::async_trait;
use serde::Serialize;

use crate::{Job, Query, RawPost};

/// Whether a source returns structured job data or free-form posts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// ATS / job-board APIs with title, company, location fields.
    JobBoard,
    /// Social platforms and forums: free text that needs extraction.
    Social,
}

/// Static description of a connector, shown by `jobhunt sources`.
#[derive(Debug, Clone, Serialize)]
pub struct SourceInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: SourceKind,
    pub homepage: &'static str,
    /// True if the user must supply credentials for this source to work.
    pub needs_key: bool,
    /// Attribution or terms the UI must respect when showing results.
    pub notes: &'static str,
}

/// One item produced by a connector.
#[derive(Debug, Clone)]
pub enum Fetched {
    Job(Job),
    Post(RawPost),
}

/// Shared resources handed to connectors on every run.
#[derive(Clone)]
pub struct FetchContext {
    pub http: reqwest::Client,
}

impl FetchContext {
    /// Build the shared HTTP client. Sources such as Reddit and HN require a
    /// descriptive User-Agent, so one is mandatory here.
    pub fn new(user_agent: &str) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(std::time::Duration::from_secs(30))
            .gzip(true)
            .build()?;
        Ok(Self { http })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectorError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{source_id}: missing credentials ({hint})")]
    MissingCredentials {
        source_id: &'static str,
        hint: String,
    },
    #[error("{0}: rate limited, try again later")]
    RateLimited(&'static str),
    #[error("unexpected response: {0}")]
    Unexpected(String),
}

/// A job source. Implement this to add a platform.
///
/// Implementations should:
/// * respect `query.since_days` and `query.limit` where the API allows,
/// * return [`Fetched::Job`] when the API is structured and [`Fetched::Post`]
///   for free text (the extract stage handles those),
/// * never scrape sites whose terms forbid it — use official APIs only.
#[async_trait]
pub trait Connector: Send + Sync {
    fn info(&self) -> SourceInfo;

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError>;
}
