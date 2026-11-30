//! End-to-end pipeline test with fake connectors (no network).

use std::sync::Arc;

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Job, Query, RawPost, SourceInfo, SourceKind,
};
use jobhunt_engine::{Config, Engine, EngineOptions};
use jobhunt_store::{SearchParams, Store};

struct FakeBoard;
struct FakeSocial;
struct Broken;

fn info(id: &'static str, kind: SourceKind) -> SourceInfo {
    SourceInfo {
        id,
        name: id,
        kind,
        homepage: "",
        needs_key: false,
        notes: "",
    }
}

#[async_trait]
impl Connector for FakeBoard {
    fn info(&self) -> SourceInfo {
        info("board", SourceKind::JobBoard)
    }
    async fn fetch(&self, _: &FetchContext, _: &Query) -> Result<Vec<Fetched>, ConnectorError> {
        let mut j = Job::new(
            "board:acme",
            "1",
            "https://acme.dev/jobs/1",
            "Senior Rust Engineer",
        );
        j.company = Some("Acme".into());
        j.description = "Tokio, Postgres".into();
        Ok(vec![Fetched::Job(j.finalize())])
    }
}

#[async_trait]
impl Connector for FakeSocial {
    fn info(&self) -> SourceInfo {
        info("social", SourceKind::Social)
    }
    async fn fetch(&self, _: &FetchContext, _: &Query) -> Result<Vec<Fetched>, ConnectorError> {
        let post = |id: &str, text: &str| {
            Fetched::Post(RawPost {
                source: "hn".into(),
                external_id: id.into(),
                url: format!("https://news.ycombinator.com/item?id={id}"),
                author: None,
                text: text.into(),
                posted_at: None,
                format_hint: Some("hn_who_is_hiring".into()),
            })
        };
        Ok(vec![
            // Same job as FakeBoard → should collapse in search.
            post(
                "100",
                "Acme | Senior Rust Engineer | Remote | $160k-$200k\nWe use Tokio.",
            ),
            post("101", "Globex | Product Designer | Berlin, Germany\nFigma."),
            post(
                "102",
                "Just a comment without pipes about the thread itself",
            ),
        ])
    }
}

#[async_trait]
impl Connector for Broken {
    fn info(&self) -> SourceInfo {
        info("broken", SourceKind::JobBoard)
    }
    async fn fetch(&self, _: &FetchContext, _: &Query) -> Result<Vec<Fetched>, ConnectorError> {
        Err(ConnectorError::RateLimited("broken"))
    }
}

#[tokio::test]
async fn run_extracts_dedupes_and_survives_failures() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let engine = Engine::with_connectors(
        Config::default(),
        store.clone(),
        vec![Box::new(FakeBoard), Box::new(FakeSocial), Box::new(Broken)],
        EngineOptions { no_llm: true },
    )
    .unwrap();
    assert_eq!(engine.extractor_name(), "heuristic");

    let report = engine.run(&engine.default_query(), &[]).await;
    let by = |id: &str| {
        report
            .sources
            .iter()
            .find(|r| r.source == id)
            .unwrap()
            .clone()
    };
    assert_eq!(by("board").new_jobs, 1);
    assert_eq!(by("social").posts_examined, 3);
    assert_eq!(by("social").new_jobs, 2, "two of three posts are jobs");
    assert!(
        by("broken")
            .error
            .as_deref()
            .unwrap()
            .contains("rate limited")
    );

    // The Acme role exists on two sources but shows once.
    let hits = store
        .search(&SearchParams {
            text: Some("rust".into()),
            limit: 10,
            collapse_duplicates: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(store.duplicates_of(&hits[0]).unwrap().len(), 1);

    // Second run: social posts were already examined, so nothing is re-extracted.
    let again = engine
        .run(&engine.default_query(), &["social".into()])
        .await;
    assert_eq!(again.sources.len(), 1);
    assert_eq!(again.sources[0].posts_examined, 0);
    assert_eq!(again.total_new, 0);
}
