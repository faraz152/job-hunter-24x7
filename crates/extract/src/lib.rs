//! Extraction: [`RawPost`] (free text) → zero or more [`Job`]s.
//!
//! Two strategies, chosen per run:
//! * [`heuristic`] — fast, free, offline rules. Good for HN's
//!   `Company | Role | Location` convention and obvious `[HIRING]` posts.
//! * [`llm`] — sends the post to the configured provider for structured
//!   extraction. Handles messy posts and multi-role posts; costs tokens.

pub mod heuristic;
pub mod llm;
mod salary;

use async_trait::async_trait;
use jobhunt_core::{Job, RawPost};

pub use salary::parse_salary;

/// Outcome of looking at one post.
#[derive(Debug, Clone, PartialEq)]
pub enum Extraction {
    /// The post is not a job offer (job seeker, discussion, spam…).
    NotAJob,
    /// One or more jobs found.
    Jobs(Vec<Job>),
}

#[async_trait]
pub trait Extractor: Send + Sync {
    fn name(&self) -> &'static str;
    async fn extract(&self, post: &RawPost) -> Extraction;
}

/// Minimal key/value cache so the LLM extractor never pays twice for the same post.
/// Implemented by the store in `jobhunt-engine`.
pub trait Cache: Send + Sync {
    fn get(&self, key: &str) -> Option<serde_json::Value>;
    fn put(&self, key: &str, value: &serde_json::Value);
}

/// A cache that remembers nothing (tests, dry runs).
pub struct NoCache;

impl Cache for NoCache {
    fn get(&self, _: &str) -> Option<serde_json::Value> {
        None
    }
    fn put(&self, _: &str, _: &serde_json::Value) {}
}
