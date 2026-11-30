use serde::{Deserialize, Serialize};

/// What the user is looking for. Connectors use it to narrow what they fetch
/// where the source supports server-side search; everything is filtered again
/// locally, so connectors may safely ignore fields they can't express.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Query {
    /// Free-text keywords, ANDed (e.g. `["rust", "backend"]`).
    pub keywords: Vec<String>,
    pub location: Option<String>,
    pub remote_only: bool,
    /// Only fetch posts from the last N days. The project's namesake default is 30.
    pub since_days: u32,
    /// Soft cap on items per connector per run.
    pub limit: usize,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            keywords: Vec::new(),
            location: None,
            remote_only: false,
            since_days: 30,
            limit: 200,
        }
    }
}

impl Query {
    pub fn keywords_joined(&self) -> String {
        self.keywords.join(" ")
    }

    pub fn since(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now() - chrono::Duration::days(i64::from(self.since_days))
    }
}
