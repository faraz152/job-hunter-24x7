//! Hacker News "Ask HN: Who is hiring?" via the Algolia HN API (no key).
//!
//! 1. Find the newest story by `whoishiring` whose title starts with
//!    "Ask HN: Who is hiring?" (the same account also posts "Who wants to be
//!    hired?" and "Freelancer?" threads, which we skip).
//! 2. Fetch the item tree; each top-level comment is one job post, by
//!    convention starting `Company | Role | Location | ...`.

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Query, RawPost, SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::{from_epoch_secs, get_json, html_to_text};

pub const DEFAULT_BASE_URL: &str = "https://hn.algolia.com/api/v1";
const THREAD_PREFIX: &str = "Ask HN: Who is hiring?";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HnConfig {
    pub enabled: bool,
    /// How many monthly threads to read (1 = current month only).
    pub threads: usize,
    pub base_url: String,
}

impl Default for HnConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threads: 1,
            base_url: DEFAULT_BASE_URL.into(),
        }
    }
}

pub struct HackerNews {
    cfg: HnConfig,
}

impl HackerNews {
    pub fn new(cfg: HnConfig) -> Self {
        Self { cfg }
    }
}

#[derive(Deserialize)]
struct SearchResp {
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    #[serde(rename = "objectID")]
    object_id: String,
    title: Option<String>,
}

#[derive(Deserialize)]
struct Item {
    id: i64,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    created_at_i: Option<i64>,
    #[serde(default)]
    children: Vec<Item>,
}

#[async_trait]
impl Connector for HackerNews {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "hn",
            name: "Hacker News — Who is hiring?",
            kind: SourceKind::Social,
            homepage: "https://news.ycombinator.com/submitted?id=whoishiring",
            needs_key: false,
            notes: "Monthly thread; one job per top-level comment.",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let base = self.cfg.base_url.trim_end_matches('/');
        let search: SearchResp = get_json(
            "hn",
            ctx.http
                .get(format!("{base}/search_by_date"))
                .query(&[("tags", "story,author_whoishiring"), ("hitsPerPage", "12")]),
        )
        .await?;

        let threads: Vec<&Hit> = search
            .hits
            .iter()
            .filter(|h| {
                h.title
                    .as_deref()
                    .is_some_and(|t| t.starts_with(THREAD_PREFIX))
            })
            .take(self.cfg.threads.max(1))
            .collect();
        if threads.is_empty() {
            return Err(ConnectorError::Unexpected(
                "hn: no 'Who is hiring?' thread found".into(),
            ));
        }

        let since = query.since();
        let mut out = Vec::new();
        for thread in threads {
            let item: Item = get_json(
                "hn",
                ctx.http.get(format!("{base}/items/{}", thread.object_id)),
            )
            .await?;
            for c in item.children {
                let Some(html) = c.text.as_deref() else {
                    continue;
                }; // deleted / dead
                let posted_at = c.created_at_i.and_then(from_epoch_secs);
                if posted_at.is_some_and(|p| p < since) {
                    continue;
                }
                out.push(Fetched::Post(RawPost {
                    source: "hn".into(),
                    external_id: c.id.to_string(),
                    url: format!("https://news.ycombinator.com/item?id={}", c.id),
                    author: c.author,
                    text: html_to_text(html),
                    posted_at,
                    format_hint: Some("hn_who_is_hiring".into()),
                }));
                if out.len() >= query.limit.max(1) * 5 {
                    // HN threads are the highest-signal source; allow more than the soft cap.
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn picks_who_is_hiring_and_skips_dead_comments() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search_by_date"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "hits": [
                { "objectID": "2", "title": "Ask HN: Who wants to be hired? (November 2026)" },
                { "objectID": "1", "title": "Ask HN: Who is hiring? (November 2026)" }
            ]})))
            .mount(&server)
            .await;
        let now = chrono::Utc::now().timestamp();
        Mock::given(method("GET"))
            .and(path("/items/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": 1, "children": [
                    { "id": 10, "author": "acme", "created_at_i": now,
                      "text": "Acme | Rust Engineer | Remote | $150k&#x2F;yr<p>We build things.", "children": [] },
                    { "id": 11, "author": null, "text": null, "children": [] }
                ]
            })))
            .mount(&server)
            .await;

        let hn = HackerNews::new(HnConfig {
            base_url: server.uri(),
            ..Default::default()
        });
        let ctx = FetchContext::new("jobhunt-test").unwrap();
        let items = hn.fetch(&ctx, &Query::default()).await.unwrap();
        assert_eq!(items.len(), 1);
        let Fetched::Post(p) = &items[0] else {
            panic!()
        };
        assert!(
            p.text
                .starts_with("Acme | Rust Engineer | Remote | $150k/yr"),
            "{}",
            p.text
        );
        assert_eq!(p.url, "https://news.ycombinator.com/item?id=10");
    }
}
