//! Résumé ↔ job matching with the configured `match` LLM profile.

use futures::StreamExt;
use jobhunt_core::{Job, text};
use jobhunt_llm::{JsonRequest, LlmProvider, extract};
use serde::{Deserialize, Serialize};
use serde_json::json;

const SYSTEM: &str = "You are a careful career advisor. Score how well a candidate fits a job \
from 0 to 100 using only the résumé and job text given. 80+ means a strong fit worth applying \
to now; 50-79 a plausible stretch; below 50 a poor fit. Be concrete and brief; never invent \
experience the résumé does not show.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchResult {
    pub job_id: String,
    pub score: u8,
    pub reasons: Vec<String>,
    pub gaps: Vec<String>,
}

#[derive(Deserialize)]
struct Out {
    score: f64,
    reasons: Vec<String>,
    gaps: Vec<String>,
}

/// Score each job against the résumé (concurrently), best first. Jobs whose
/// call fails are skipped and logged.
pub async fn match_jobs(
    provider: &dyn LlmProvider,
    resume: &str,
    jobs: &[Job],
    concurrency: usize,
) -> Vec<MatchResult> {
    let schema = json!({
        "type": "object",
        "properties": {
            "score":   { "type": "number", "description": "0-100" },
            "reasons": { "type": "array", "items": { "type": "string" }, "description": "Up to 3 reasons it fits" },
            "gaps":    { "type": "array", "items": { "type": "string" }, "description": "Up to 3 missing requirements" }
        },
        "required": ["score", "reasons", "gaps"]
    });
    let resume = text::truncate(resume, 15_000);
    let mut results: Vec<MatchResult> = futures::stream::iter(jobs)
        .map(|job| {
            let schema = &schema;
            let resume = &resume;
            async move {
                let user = format!(
                    "RÉSUMÉ:\n{resume}\n\nJOB: {} at {}\nLocation: {} ({})\n\n{}",
                    job.title,
                    job.company.as_deref().unwrap_or("unknown company"),
                    job.location.as_deref().unwrap_or("unspecified"),
                    job.remote.as_str(),
                    text::truncate(&job.description, 8_000),
                );
                let req = JsonRequest {
                    system: SYSTEM,
                    user: &user,
                    schema_name: "fit",
                    schema,
                    max_tokens: 4_000,
                };
                match extract::<Out>(provider, &req).await {
                    Ok(o) => Some(MatchResult {
                        job_id: job.id.clone(),
                        score: o.score.clamp(0.0, 100.0).round() as u8,
                        reasons: o.reasons.into_iter().take(3).collect(),
                        gaps: o.gaps.into_iter().take(3).collect(),
                    }),
                    Err(e) => {
                        tracing::warn!(job = %job.id, error = %e, "match failed");
                        None
                    }
                }
            }
        })
        .buffer_unordered(concurrency.max(1))
        .filter_map(|r| async move { r })
        .collect()
        .await;
    results.sort_by_key(|r| std::cmp::Reverse(r.score));
    results
}
