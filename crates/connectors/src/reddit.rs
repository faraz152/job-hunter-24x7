//! Reddit via the official OAuth API (app-only, `client_credentials`).
//!
//! Since 2026 unauthenticated `.json` endpoints are blocked, and new API apps
//! need Reddit's approval. Each user registers their own app and sets
//! `REDDIT_CLIENT_ID` / `REDDIT_CLIENT_SECRET`. Free tier: non-commercial,
//! ~100 queries/minute.

use async_trait::async_trait;
use jobhunt_core::{
    Connector, ConnectorError, FetchContext, Fetched, Query, RawPost, SourceInfo, SourceKind,
};
use serde::Deserialize;

use crate::{env_secret, from_epoch_secs, get_json};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RedditConfig {
    pub subreddits: Vec<String>,
    pub client_id_env: String,
    pub client_secret_env: String,
    pub auth_url: String,
    pub api_url: String,
}

impl Default for RedditConfig {
    fn default() -> Self {
        Self {
            subreddits: vec!["forhire".into(), "remotejs".into(), "rustjob".into()],
            client_id_env: "REDDIT_CLIENT_ID".into(),
            client_secret_env: "REDDIT_CLIENT_SECRET".into(),
            auth_url: "https://www.reddit.com/api/v1/access_token".into(),
            api_url: "https://oauth.reddit.com".into(),
        }
    }
}

pub struct Reddit {
    cfg: RedditConfig,
}

impl Reddit {
    pub fn new(cfg: RedditConfig) -> Self {
        Self { cfg }
    }

    async fn token(&self, ctx: &FetchContext) -> Result<String, ConnectorError> {
        let id = env_secret("reddit", &self.cfg.client_id_env)?;
        let secret = env_secret("reddit", &self.cfg.client_secret_env)?;
        #[derive(Deserialize)]
        struct Tok {
            access_token: String,
        }
        let req = ctx
            .http
            .post(&self.cfg.auth_url)
            .basic_auth(id, Some(secret))
            .form(&[("grant_type", "client_credentials")]);
        let tok: Tok = get_json("reddit", req).await?;
        Ok(tok.access_token)
    }
}

#[derive(Deserialize)]
struct Listing {
    data: ListingData,
}

#[derive(Deserialize)]
struct ListingData {
    children: Vec<Child>,
}

#[derive(Deserialize)]
struct Child {
    data: PostData,
}

#[derive(Deserialize)]
struct PostData {
    name: String,
    title: String,
    #[serde(default)]
    selftext: String,
    author: Option<String>,
    created_utc: Option<f64>,
    permalink: String,
    link_flair_text: Option<String>,
}

#[async_trait]
impl Connector for Reddit {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "reddit",
            name: "Reddit",
            kind: SourceKind::Social,
            homepage: "https://www.reddit.com/dev/api",
            needs_key: true,
            notes: "Register your own Reddit app (approval required); non-commercial free tier.",
        }
    }

    async fn fetch(
        &self,
        ctx: &FetchContext,
        query: &Query,
    ) -> Result<Vec<Fetched>, ConnectorError> {
        let token = self.token(ctx).await?;
        let since = query.since();
        let mut out = Vec::new();
        for sub in &self.cfg.subreddits {
            let url = format!("{}/r/{sub}/new", self.cfg.api_url.trim_end_matches('/'));
            let listing: Listing = get_json(
                "reddit",
                ctx.http
                    .get(url)
                    .bearer_auth(&token)
                    .query(&[("limit", "100")]),
            )
            .await?;
            for c in listing.data.children {
                let p = c.data;
                let posted_at = p.created_utc.and_then(|t| from_epoch_secs(t as i64));
                if posted_at.is_some_and(|d| d < since) {
                    continue;
                }
                // r/forhire marks offers with a [Hiring] title tag or flair; keep the
                // flair in the text so the extractor can see it.
                let flair = p
                    .link_flair_text
                    .map(|f| format!("[{f}] "))
                    .unwrap_or_default();
                out.push(Fetched::Post(RawPost {
                    source: format!("reddit:{sub}"),
                    external_id: p.name,
                    url: format!("https://www.reddit.com{}", p.permalink),
                    author: p.author,
                    text: format!("{flair}{}\n\n{}", p.title, p.selftext)
                        .trim()
                        .to_string(),
                    posted_at,
                    format_hint: None,
                }));
            }
        }
        Ok(out)
    }
}
