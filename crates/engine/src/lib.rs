//! The jobhunt pipeline: fetch (all sources concurrently) → extract (social
//! posts → jobs) → store (upsert + dedupe). Shared by the CLI and the web UI.

pub mod config;
mod matching;

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::future::join_all;
use jobhunt_connectors as c;
use jobhunt_core::{Connector, FetchContext, Fetched, Job, Query, SourceInfo};
use jobhunt_extract::{
    Cache, Extraction, Extractor, heuristic::HeuristicExtractor, llm::LlmExtractor,
};
use jobhunt_llm::LlmProvider;
use jobhunt_store::Store;
use serde::Serialize;

pub use config::Config;
pub use matching::{MatchResult, match_jobs};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("config: {0}")]
    Config(String),
    #[error(transparent)]
    Store(#[from] jobhunt_store::StoreError),
    #[error(transparent)]
    Llm(#[from] jobhunt_llm::LlmError),
}

/// What happened for one source during a run.
#[derive(Debug, Clone, Serialize)]
pub struct SourceReport {
    pub source: String,
    pub fetched: usize,
    /// Social posts examined by the extractor (excludes ones seen in earlier runs).
    pub posts_examined: usize,
    pub jobs: usize,
    pub new_jobs: usize,
    pub error: Option<String>,
    pub duration_ms: u128,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub sources: Vec<SourceReport>,
    pub extractor: &'static str,
    pub total_new: usize,
}

pub struct Engine {
    pub config: Config,
    pub store: Arc<Store>,
    ctx: FetchContext,
    connectors: Vec<Box<dyn Connector>>,
    extractor: Arc<dyn Extractor>,
    match_provider: Option<Arc<dyn LlmProvider>>,
}

/// Adapts the store's LLM cache table to the extractor's `Cache` trait.
struct StoreCache(Arc<Store>);

impl Cache for StoreCache {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.0.cache_get(key).ok().flatten()
    }
    fn put(&self, key: &str, value: &serde_json::Value) {
        if let Err(e) = self.0.cache_put(key, value) {
            tracing::warn!(error = %e, "failed to write LLM cache");
        }
    }
}

/// Options for building an engine.
#[derive(Debug, Clone, Default)]
pub struct EngineOptions {
    /// Force heuristic extraction even if an LLM profile is configured.
    pub no_llm: bool,
}

impl Engine {
    pub fn new(config: Config, opts: EngineOptions) -> Result<Self, EngineError> {
        let store = Arc::new(Store::open(&config.storage.path)?);
        Self::with_store(config, store, opts)
    }

    pub fn with_store(
        config: Config,
        store: Arc<Store>,
        opts: EngineOptions,
    ) -> Result<Self, EngineError> {
        let connectors = build_connectors(&config);
        Self::with_connectors(config, store, connectors, opts)
    }

    /// Build with an explicit connector list (tests, embedding, custom sources).
    pub fn with_connectors(
        config: Config,
        store: Arc<Store>,
        connectors: Vec<Box<dyn Connector>>,
        opts: EngineOptions,
    ) -> Result<Self, EngineError> {
        let ctx = FetchContext::new(&config.http.user_agent)
            .map_err(|e| EngineError::Config(format!("http client: {e}")))?;

        let heuristic: Arc<dyn Extractor> = Arc::new(HeuristicExtractor);
        let extractor: Arc<dyn Extractor> = match (&config.llm.extract, opts.no_llm) {
            (Some(profile), false) => match config.llm.build(profile, &ctx.http) {
                Ok(p) => Arc::new(
                    LlmExtractor::new(Arc::from(p), Arc::new(StoreCache(store.clone())))
                        .with_fallback(heuristic.clone()),
                ),
                Err(e) => {
                    tracing::warn!(error = %e, "LLM extraction unavailable, using heuristics");
                    heuristic
                }
            },
            _ => heuristic,
        };
        let match_provider = match &config.llm.match_ {
            Some(p) if !opts.no_llm => config.llm.build(p, &ctx.http).ok().map(Arc::from),
            _ => None,
        };
        Ok(Self {
            config,
            store,
            ctx,
            connectors,
            extractor,
            match_provider,
        })
    }

    /// Info about every enabled source.
    pub fn sources(&self) -> Vec<SourceInfo> {
        self.connectors.iter().map(|c| c.info()).collect()
    }

    pub fn extractor_name(&self) -> &'static str {
        self.extractor.name()
    }

    pub fn default_query(&self) -> Query {
        Query {
            since_days: self.config.defaults.since_days,
            limit: self.config.defaults.limit,
            ..Default::default()
        }
    }

    pub fn match_provider(&self) -> Option<&Arc<dyn LlmProvider>> {
        self.match_provider.as_ref()
    }

    /// Fetch from the enabled sources (or only those in `only`), extract and store.
    pub async fn run(&self, query: &Query, only: &[String]) -> RunReport {
        let selected: Vec<&dyn Connector> = self
            .connectors
            .iter()
            .map(|c| c.as_ref())
            .filter(|c| only.is_empty() || only.iter().any(|o| o == c.info().id))
            .collect();

        let fetches = selected.iter().map(|c| async move {
            let started = Instant::now();
            // A stuck source must not hold up the others.
            let r = tokio::time::timeout(Duration::from_secs(120), c.fetch(&self.ctx, query)).await;
            let r = r.unwrap_or_else(|_| {
                Err(jobhunt_core::ConnectorError::Unexpected(
                    "timed out after 120s".into(),
                ))
            });
            (c.info().id, r, started)
        });

        let mut reports = Vec::new();
        for (id, result, started) in join_all(fetches).await {
            let report = match result {
                Ok(items) => self.process(id, items).await,
                Err(e) => SourceReport {
                    source: id.into(),
                    fetched: 0,
                    posts_examined: 0,
                    jobs: 0,
                    new_jobs: 0,
                    error: Some(e.to_string()),
                    duration_ms: 0,
                },
            };
            reports.push(SourceReport {
                duration_ms: started.elapsed().as_millis(),
                ..report
            });
        }
        let total_new = reports.iter().map(|r| r.new_jobs).sum();
        RunReport {
            sources: reports,
            extractor: self.extractor.name(),
            total_new,
        }
    }

    async fn process(&self, source: &str, items: Vec<Fetched>) -> SourceReport {
        let fetched = items.len();
        let mut jobs: Vec<Job> = Vec::new();
        let mut posts = Vec::new();
        for item in items {
            match item {
                Fetched::Job(j) => jobs.push(j),
                Fetched::Post(p) => {
                    let id = Job::make_id(&p.source, &p.external_id);
                    if !self.store.post_seen(&id).unwrap_or(false) {
                        posts.push((id, p));
                    }
                }
            }
        }
        let posts_examined = posts.len();
        let concurrency = self.config.defaults.extract_concurrency.max(1);
        let extracted: Vec<(String, Extraction)> = futures::stream::iter(posts)
            .map(|(id, p)| async move { (id, self.extractor.extract(&p).await) })
            .buffer_unordered(concurrency)
            .collect()
            .await;
        for (id, ex) in extracted {
            let is_job = matches!(ex, Extraction::Jobs(_));
            if let Extraction::Jobs(js) = ex {
                jobs.extend(js);
            }
            if let Err(e) = self.store.mark_post_seen(&id, is_job) {
                tracing::warn!(error = %e, "mark_post_seen failed");
            }
        }

        let (new_jobs, error) = match self.store.upsert_jobs(&jobs) {
            Ok(n) => (n, None),
            Err(e) => (0, Some(format!("store: {e}"))),
        };
        SourceReport {
            source: source.into(),
            fetched,
            posts_examined,
            jobs: jobs.len(),
            new_jobs,
            error,
            duration_ms: 0,
        }
    }
}

fn build_connectors(cfg: &Config) -> Vec<Box<dyn Connector>> {
    let s = &cfg.sources;
    let mut v: Vec<Box<dyn Connector>> = Vec::new();
    if let Some(x) = s.hn.clone().filter(|x| x.enabled) {
        v.push(Box::new(c::hn::HackerNews::new(x)));
    }
    if let Some(x) = s.greenhouse.clone().filter(|x| !x.boards.is_empty()) {
        v.push(Box::new(c::greenhouse::Greenhouse::new(x)));
    }
    if let Some(x) = s
        .lever
        .clone()
        .filter(|x| !x.companies.is_empty() || !x.eu_companies.is_empty())
    {
        v.push(Box::new(c::lever::Lever::new(x)));
    }
    if let Some(x) = s.ashby.clone().filter(|x| !x.orgs.is_empty()) {
        v.push(Box::new(c::ashby::Ashby::new(x)));
    }
    if let Some(x) = s.remoteok.clone().filter(|x| x.enabled) {
        v.push(Box::new(c::remoteok::RemoteOk::new(x)));
    }
    if let Some(x) = s.arbeitnow.clone().filter(|x| x.enabled) {
        v.push(Box::new(c::arbeitnow::Arbeitnow::new(x)));
    }
    if let Some(x) = s.adzuna.clone() {
        v.push(Box::new(c::adzuna::Adzuna::new(x)));
    }
    if let Some(x) = s.mastodon.clone().filter(|x| x.enabled) {
        v.push(Box::new(c::mastodon::Mastodon::new(x)));
    }
    if let Some(x) = s.bluesky.clone().filter(|x| x.enabled) {
        v.push(Box::new(c::bluesky::Bluesky::new(x)));
    }
    if let Some(x) = s.reddit.clone() {
        v.push(Box::new(c::reddit::Reddit::new(x)));
    }
    v
}
