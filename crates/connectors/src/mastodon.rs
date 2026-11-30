//! Mastodon hashtag timelines (no key on most instances).
//!
//! Each instance only sees its federated slice of the network, so query a few
//! and dedupe on the post's canonical `uri` (used as the external id).

use std::collections::HashSet;

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Query, RawPost, SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::{get_json, html_to_text, parse_rfc3339};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MastodonConfig {
    pub enabled: bool,
    /// Instance hosts, e.g. `["mastodon.social", "fosstodon.org"]`.
    pub instances: Vec<String>,
    /// Hashtags without `#`.
    pub hashtags: Vec<String>,
    /// Posts per hashtag per instance (max 40).
    pub limit: u32,
    /// Use plain http (tests only).
    #[serde(skip)]
    pub insecure_http: bool,
}

impl Default for MastodonConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            instances: vec!["mastodon.social".into(), "fosstodon.org".into()],
            hashtags: vec!["hiring".into(), "FediHire".into()],
            limit: 40,
            insecure_http: false,
        }
    }
}

pub struct Mastodon {
    cfg: MastodonConfig,
}

impl Mastodon {
    pub fn new(cfg: MastodonConfig) -> Self {
        Self { cfg }
    }
}

#[derive(Deserialize)]
struct Status {
    uri: String,
    url: Option<String>,
    created_at: Option<String>,
    content: String,
    account: Account,
    #[serde(default)]
    reblog: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Account {
    acct: String,
    display_name: Option<String>,
}

#[async_trait]
impl Connector for Mastodon {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "mastodon",
            name: "Mastodon hashtags",
            kind: SourceKind::Social,
            homepage: "https://docs.joinmastodon.org/methods/timelines/#tag",
            needs_key: false,
            notes: "Public hashtag timelines; some instances restrict them.",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let scheme = if self.cfg.insecure_http {
            "http"
        } else {
            "https"
        };
        let since = query.since();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut errors = Vec::new();
        for instance in &self.cfg.instances {
            for tag in &self.cfg.hashtags {
                let url = format!(
                    "{scheme}://{instance}/api/v1/timelines/tag/{}",
                    tag.trim_start_matches('#')
                );
                let statuses: Vec<Status> = match get_json(
                    "mastodon",
                    ctx.http
                        .get(url)
                        .query(&[("limit", self.cfg.limit.min(40))]),
                )
                .await
                {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::warn!(instance, tag, error = %e, "mastodon timeline failed");
                        errors.push(e.to_string());
                        continue;
                    }
                };
                for s in statuses {
                    if s.reblog.is_some() || !seen.insert(s.uri.clone()) {
                        continue;
                    }
                    let posted_at = s.created_at.as_deref().and_then(parse_rfc3339);
                    if posted_at.is_some_and(|d| d < since) {
                        continue;
                    }
                    out.push(Fetched::Post(RawPost {
                        source: "mastodon".into(),
                        url: s.url.unwrap_or_else(|| s.uri.clone()),
                        external_id: s.uri,
                        author: Some(
                            s.account
                                .display_name
                                .filter(|d| !d.is_empty())
                                .unwrap_or(s.account.acct),
                        ),
                        text: html_to_text(&s.content),
                        posted_at,
                        format_hint: None,
                    }));
                }
            }
        }
        if out.is_empty() && !errors.is_empty() {
            return Err(ConnectorError::Unexpected(errors.join("; ")));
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
    async fn dedupes_across_tags_and_skips_boosts() {
        let server = MockServer::start().await;
        let now = chrono::Utc::now().to_rfc3339();
        let status = json!({ "uri": "https://a.social/users/x/statuses/1", "url": "https://a.social/@x/1", "created_at": now,
            "content": "<p>We're hiring a Rust Engineer! <a href=\"#\">#hiring</a></p>", "account": { "acct": "x@a.social", "display_name": "Acme" } });
        let boost = json!({ "uri": "u2", "content": "", "account": { "acct": "y" }, "reblog": {} });
        for tag in ["hiring", "FediHire"] {
            Mock::given(method("GET"))
                .and(path(format!("/api/v1/timelines/tag/{tag}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([status, boost])))
                .mount(&server)
                .await;
        }
        let host = server.uri().trim_start_matches("http://").to_string();
        let m = Mastodon::new(MastodonConfig {
            instances: vec![host],
            insecure_http: true,
            ..Default::default()
        });
        let ctx = FetchContext::new("jobhunt-test").unwrap();
        let items = m.fetch(&ctx, &Query::default()).await.unwrap();
        assert_eq!(items.len(), 1);
        let Fetched::Post(p) = &items[0] else {
            panic!()
        };
        assert_eq!(p.author.as_deref(), Some("Acme"));
        assert!(p.text.contains("hiring a Rust Engineer"), "{}", p.text);
    }
}
