//! `jobhunt.toml`. Every section is optional; with no file at all, the keyless
//! sources (HN, Remote OK, Arbeitnow, Mastodon, Bluesky) run with heuristics only.

use std::path::{Path, PathBuf};

use jobhunt_connectors::{
    adzuna::AdzunaConfig, arbeitnow::ArbeitnowConfig, ashby::AshbyConfig, bluesky::BlueskyConfig,
    greenhouse::GreenhouseConfig, hn::HnConfig, lever::LeverConfig, mastodon::MastodonConfig,
    reddit::RedditConfig, remoteok::RemoteOkConfig,
};
use jobhunt_llm::LlmConfig;
use serde::Deserialize;

use crate::EngineError;

pub const DEFAULT_CONFIG_FILE: &str = "jobhunt.toml";
pub const EXAMPLE_CONFIG: &str = include_str!("../../../jobhunt.example.toml");

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub storage: StorageConfig,
    pub http: HttpConfig,
    pub defaults: DefaultsConfig,
    pub sources: SourcesConfig,
    pub llm: LlmConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub path: PathBuf,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            path: PathBuf::from("data/jobhunt.db"),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpConfig {
    /// Sent with every request. Several APIs require a descriptive UA with a contact URL.
    pub user_agent: String,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            user_agent: format!(
                "jobhunt/{} (+https://github.com/faraz152/job-hunter-24x7)",
                env!("CARGO_PKG_VERSION")
            ),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DefaultsConfig {
    pub since_days: u32,
    pub limit: usize,
    /// Max concurrent extraction calls (matters for LLM rate limits).
    pub extract_concurrency: usize,
}

impl Default for DefaultsConfig {
    fn default() -> Self {
        Self {
            since_days: 30,
            limit: 200,
            extract_concurrency: 4,
        }
    }
}

/// A source runs when its section is present (or it is keyless and on by
/// default) and `enabled` isn't false. Board-based sources need a list of
/// companies, so they only run once configured.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourcesConfig {
    pub hn: Option<HnConfig>,
    pub remoteok: Option<RemoteOkConfig>,
    pub arbeitnow: Option<ArbeitnowConfig>,
    pub mastodon: Option<MastodonConfig>,
    pub bluesky: Option<BlueskyConfig>,
    pub greenhouse: Option<GreenhouseConfig>,
    pub lever: Option<LeverConfig>,
    pub ashby: Option<AshbyConfig>,
    pub adzuna: Option<AdzunaConfig>,
    pub reddit: Option<RedditConfig>,
}

impl Default for SourcesConfig {
    fn default() -> Self {
        Self {
            hn: Some(HnConfig::default()),
            remoteok: Some(RemoteOkConfig::default()),
            arbeitnow: Some(ArbeitnowConfig::default()),
            mastodon: Some(MastodonConfig::default()),
            bluesky: Some(BlueskyConfig::default()),
            greenhouse: None,
            lever: None,
            ashby: None,
            adzuna: None,
            reddit: None,
        }
    }
}

impl Config {
    /// Load from `path`, or defaults if it doesn't exist and `required` is false.
    pub fn load(path: &Path, required: bool) -> Result<Self, EngineError> {
        match std::fs::read_to_string(path) {
            Ok(s) => {
                Self::parse(&s).map_err(|e| EngineError::Config(format!("{}: {e}", path.display())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !required => Ok(Self::default()),
            Err(e) => Err(EngineError::Config(format!("{}: {e}", path.display()))),
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        toml::from_str(s).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_parses() {
        let cfg = Config::parse(EXAMPLE_CONFIG).expect("jobhunt.example.toml must stay valid");
        assert!(cfg.sources.hn.is_some());
        assert!(!cfg.llm.profiles.is_empty());
    }

    #[test]
    fn empty_config_enables_keyless_sources() {
        let cfg = Config::parse("").unwrap();
        assert!(cfg.sources.hn.is_some() && cfg.sources.mastodon.is_some());
        assert!(cfg.sources.greenhouse.is_none());
    }

    #[test]
    fn typos_are_rejected() {
        assert!(Config::parse("[sources.hn]\nenabeld = true").is_err());
    }
}
