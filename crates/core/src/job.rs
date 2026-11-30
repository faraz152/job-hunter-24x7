use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::text;

/// Where the job can be done from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteKind {
    Remote,
    Hybrid,
    Onsite,
    #[default]
    Unknown,
}

impl RemoteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Remote => "remote",
            Self::Hybrid => "hybrid",
            Self::Onsite => "onsite",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "remote" => Self::Remote,
            "hybrid" => Self::Hybrid,
            "onsite" | "on-site" | "office" => Self::Onsite,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SalaryPeriod {
    Hour,
    Day,
    Month,
    #[default]
    Year,
}

/// A salary range. Amounts are in whole units of `currency` per `period`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Salary {
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// ISO 4217 code when known (e.g. "USD", "EUR").
    pub currency: Option<String>,
    #[serde(default)]
    pub period: SalaryPeriod,
}

/// How a [`Job`]'s structured fields were obtained. Useful for showing
/// confidence in the UI and for re-processing heuristic results with an LLM later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionMethod {
    /// The source returned structured fields (ATS / job-board APIs).
    #[default]
    Structured,
    /// Parsed from free text with rules.
    Heuristic,
    /// Parsed from free text by an LLM.
    Llm,
}

impl ExtractionMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Structured => "structured",
            Self::Heuristic => "heuristic",
            Self::Llm => "llm",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "heuristic" => Self::Heuristic,
            "llm" => Self::Llm,
            _ => Self::Structured,
        }
    }
}

/// A normalized job posting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// Stable id: hash of `source` + `external_id`.
    pub id: String,
    /// Connector id plus optional sub-source, e.g. `"hn"` or `"greenhouse:stripe"`.
    pub source: String,
    /// The id the source uses for this posting.
    pub external_id: String,
    /// Where a human should go to read / apply.
    pub url: String,
    pub title: String,
    pub company: Option<String>,
    pub location: Option<String>,
    pub remote: RemoteKind,
    pub salary: Option<Salary>,
    /// Plain-text description (HTML stripped).
    pub description: String,
    pub tags: Vec<String>,
    pub posted_at: Option<DateTime<Utc>>,
    pub fetched_at: DateTime<Utc>,
    /// Cross-source duplicate key: normalized company + title.
    pub fingerprint: String,
    pub extraction: ExtractionMethod,
}

impl Job {
    /// Start a job with the required fields; set the optional ones directly
    /// and call [`Job::finalize`] before storing it.
    pub fn new(
        source: impl Into<String>,
        external_id: impl Into<String>,
        url: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        let source = source.into();
        let external_id = external_id.into();
        Self {
            id: Self::make_id(&source, &external_id),
            source,
            external_id,
            url: url.into(),
            title: text::squash_whitespace(&title.into()),
            company: None,
            location: None,
            remote: RemoteKind::Unknown,
            salary: None,
            description: String::new(),
            tags: Vec::new(),
            posted_at: None,
            fetched_at: Utc::now(),
            fingerprint: String::new(),
            extraction: ExtractionMethod::Structured,
        }
    }

    pub fn make_id(source: &str, external_id: &str) -> String {
        short_hash(&format!("{source}\u{1f}{external_id}"))
    }

    /// Recompute derived fields (id, fingerprint, remote guess). Idempotent.
    pub fn finalize(mut self) -> Self {
        self.id = Self::make_id(&self.source, &self.external_id);
        self.fingerprint = Self::make_fingerprint(self.company.as_deref(), &self.title);
        if self.remote == RemoteKind::Unknown {
            self.remote =
                text::guess_remote(self.location.as_deref().unwrap_or_default(), &self.title);
        }
        self
    }

    /// Two postings with the same fingerprint are treated as the same job
    /// posted in several places.
    pub fn make_fingerprint(company: Option<&str>, title: &str) -> String {
        let c = text::normalize_key(company.unwrap_or(""));
        let t = text::normalize_key(title);
        short_hash(&format!("{c}|{t}"))
    }
}

/// Unstructured text from a social platform that might describe one or more jobs.
/// The extract stage turns these into [`Job`]s (or discards them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawPost {
    pub source: String,
    pub external_id: String,
    pub url: String,
    pub author: Option<String>,
    /// Plain text (HTML already stripped by the connector).
    pub text: String,
    pub posted_at: Option<DateTime<Utc>>,
    /// Source-specific hint about the post's format, e.g. `"hn_who_is_hiring"`,
    /// so the heuristic extractor can apply a tailored parser.
    pub format_hint: Option<String>,
}

fn short_hash(s: &str) -> String {
    let digest = Sha256::digest(s.as_bytes());
    hex::encode(&digest[..10])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_ignores_case_and_punctuation() {
        let a = Job::make_fingerprint(Some("Acme, Inc."), "Senior Rust Engineer");
        let b = Job::make_fingerprint(Some("acme inc"), "senior  rust engineer!");
        assert_eq!(a, b);
    }

    #[test]
    fn id_is_stable() {
        assert_eq!(Job::make_id("hn", "1"), Job::make_id("hn", "1"));
        assert_ne!(Job::make_id("hn", "1"), Job::make_id("hn", "2"));
    }

    #[test]
    fn finalize_guesses_remote() {
        let mut j = Job::new("t", "1", "https://x", "Backend Engineer (Remote)");
        j.location = Some("Anywhere".into());
        assert_eq!(j.finalize().remote, RemoteKind::Remote);
    }
}
