#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{provider}: authentication failed — check the API key in ${env}")]
    Auth { provider: String, env: String },
    #[error("{0}: missing API key (set ${1})")]
    MissingKey(String, String),
    #[error("{0}: rate limited")]
    RateLimited(String),
    #[error("{provider}: API error {status}: {body}")]
    Api {
        provider: String,
        status: u16,
        body: String,
    },
    /// The model declined (safety classifier). Not retried on other providers
    /// automatically — the same content would likely be declined again.
    #[error("{provider}: model declined the request (category: {category})")]
    Refused { provider: String, category: String },
    #[error("response did not match schema: {0}")]
    Schema(String),
    #[error("config error: {0}")]
    Config(String),
}

impl LlmError {
    /// Whether a fallback provider might succeed where this one failed.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Http(_) | Self::RateLimited(_) => true,
            Self::Api { status, .. } => *status >= 500 || *status == 408 || *status == 529,
            _ => false,
        }
    }

    pub(crate) fn from_status(
        provider: &str,
        env: &str,
        status: reqwest::StatusCode,
        body: String,
    ) -> Self {
        match status.as_u16() {
            401 | 403 => Self::Auth {
                provider: provider.into(),
                env: env.into(),
            },
            429 => Self::RateLimited(provider.into()),
            s => Self::Api {
                provider: provider.into(),
                status: s,
                body: truncate(&body, 500),
            },
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}
