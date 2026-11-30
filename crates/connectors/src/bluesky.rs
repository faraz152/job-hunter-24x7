//! Bluesky post search via `app.bsky.feed.searchPosts`.
//!
//! As of 2026-11, unauthenticated search works on `api.bsky.app` but not on
//! `public.api.bsky.app` (403) or `bsky.social` (401). This is undocumented, so
//! the host is configurable; app-password auth is on the roadmap.

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Query, RawPost, SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::{get_json, parse_rfc3339};

pub const DEFAULT_BASE_URL: &str = "https://api.bsky.app";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BlueskyConfig {
    pub enabled: bool,
    /// Search queries; query keywords are appended to each.
    pub queries: Vec<String>,
    /// Max 100.
    pub limit: u32,
    pub base_url: String,
}

impl Default for BlueskyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            queries: vec!["#hiring".into()],
            limit: 100,
            base_url: DEFAULT_BASE_URL.into(),
        }
    }
}

pub struct Bluesky {
    cfg: BlueskyConfig,
}

impl Bluesky {
    pub fn new(cfg: BlueskyConfig) -> Self {
        Self { cfg }
    }
}

#[derive(Deserialize)]
struct Resp {
    posts: Vec<Post>,
}

#[derive(Deserialize)]
struct Post {
    uri: String,
    author: Author,
    record: Record,
}

#[derive(Deserialize)]
struct Author {
    handle: String,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct Record {
    text: String,
    #[serde(rename = "createdAt")]
    created_at: Option<String>,
}

/// `at://did/app.bsky.feed.post/<rkey>` → `https://bsky.app/profile/<handle>/post/<rkey>`
fn web_url(uri: &str, handle: &str) -> String {
    let rkey = uri.rsplit('/').next().unwrap_or_default();
    format!("https://bsky.app/profile/{handle}/post/{rkey}")
}

#[async_trait]
impl Connector for Bluesky {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "bluesky",
            name: "Bluesky search",
            kind: SourceKind::Social,
            homepage: "https://docs.bsky.app/docs/api/app-bsky-feed-search-posts",
            needs_key: false,
            notes: "Relies on undocumented unauthenticated search on api.bsky.app; may need auth in future.",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let url = format!(
            "{}/xrpc/app.bsky.feed.searchPosts",
            self.cfg.base_url.trim_end_matches('/')
        );
        // The unauthenticated endpoint rejects `since` with HTTP 400 (checked
        // 2026-11-30), so the date window is applied locally instead.
        let since = query.since();
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for q in &self.cfg.queries {
            let q = if query.keywords.is_empty() {
                q.clone()
            } else {
                format!("{q} {}", query.keywords_joined())
            };
            let params = [
                ("q", q),
                ("sort", "latest".into()),
                ("limit", self.cfg.limit.min(100).to_string()),
            ];
            let resp: Resp = get_json("bluesky", ctx.http.get(&url).query(&params)).await?;
            for p in resp.posts {
                let posted_at = p.record.created_at.as_deref().and_then(parse_rfc3339);
                if posted_at.is_some_and(|d| d < since) || !seen.insert(p.uri.clone()) {
                    continue;
                }
                out.push(Fetched::Post(RawPost {
                    source: "bluesky".into(),
                    url: web_url(&p.uri, &p.author.handle),
                    external_id: p.uri,
                    author: Some(
                        p.author
                            .display_name
                            .filter(|d| !d.is_empty())
                            .unwrap_or(p.author.handle),
                    ),
                    text: p.record.text,
                    posted_at,
                    format_hint: None,
                }));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_web_url() {
        assert_eq!(
            web_url(
                "at://did:plc:abc/app.bsky.feed.post/3n3jjr",
                "acme.bsky.social"
            ),
            "https://bsky.app/profile/acme.bsky.social/post/3n3jjr"
        );
    }
}
