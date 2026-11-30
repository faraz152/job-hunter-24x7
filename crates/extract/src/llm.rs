//! LLM-backed extraction via any [`LlmProvider`].

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use jobhunt_core::{ExtractionMethod, Job, RawPost, RemoteKind, Salary, SalaryPeriod, text};
use jobhunt_llm::{JsonRequest, LlmProvider, cache_key, extract};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Cache, Extraction, Extractor};

const TASK: &str = "extract_jobs_v1";
/// Posts longer than this are cut before sending; HN/Reddit job posts are
/// almost always far shorter, and the full text is still stored locally.
const MAX_INPUT_CHARS: usize = 12_000;
/// Generous because models with always-on thinking spend output tokens reasoning
/// before they answer; too low a cap truncates the JSON.
const MAX_OUTPUT_TOKENS: u32 = 8_000;

const SYSTEM: &str = "You extract job openings from social media posts for a job search engine. \
Only report roles the author's organisation is offering. Posts by people looking for work, \
discussions, news, and ads for courses are NOT job posts. Never invent details: use null when \
a field is not stated. One post may list several roles; return each separately.";

/// Kept within the JSON Schema subset every provider's structured-output mode
/// accepts: nullable fields use `anyOf` with `null`, no numeric/length limits.
static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    let s = json!({ "type": "string" });
    let n = json!({ "type": "number" });
    let null_type = json!({ "type": "null" });
    let opt = |t: &Value| json!({ "anyOf": [t, null_type] });
    json!({
        "type": "object",
        "properties": {
            "is_job_post": { "type": "boolean" },
            "jobs": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "title":         s,
                        "company":       opt(&s),
                        "location":      opt(&s),
                        "remote":        { "type": "string", "enum": ["remote", "hybrid", "onsite", "unknown"] },
                        "salary_min":    opt(&n),
                        "salary_max":    opt(&n),
                        "currency":      opt(&json!({ "type": "string", "description": "ISO 4217 code" })),
                        "salary_period": opt(&json!({ "type": "string", "enum": ["hour", "day", "month", "year"] })),
                        "apply_url":     opt(&s),
                        "skills":        { "type": "array", "items": s }
                    },
                    "required": ["title", "company", "location", "remote", "salary_min", "salary_max",
                                 "currency", "salary_period", "apply_url", "skills"]
                }
            }
        },
        "required": ["is_job_post", "jobs"]
    })
});

#[derive(Debug, Serialize, Deserialize)]
struct Output {
    is_job_post: bool,
    #[serde(default)]
    jobs: Vec<OutJob>,
}

#[derive(Debug, Serialize, Deserialize)]
struct OutJob {
    title: String,
    company: Option<String>,
    location: Option<String>,
    #[serde(default)]
    remote: Option<String>,
    salary_min: Option<f64>,
    salary_max: Option<f64>,
    currency: Option<String>,
    salary_period: Option<String>,
    apply_url: Option<String>,
    #[serde(default)]
    skills: Vec<String>,
}

pub struct LlmExtractor {
    provider: Arc<dyn LlmProvider>,
    cache: Arc<dyn Cache>,
    /// Used when the LLM call fails (no key, outage) so a run still produces results.
    fallback: Option<Arc<dyn Extractor>>,
}

impl LlmExtractor {
    pub fn new(provider: Arc<dyn LlmProvider>, cache: Arc<dyn Cache>) -> Self {
        Self {
            provider,
            cache,
            fallback: None,
        }
    }

    pub fn with_fallback(mut self, fallback: Arc<dyn Extractor>) -> Self {
        self.fallback = Some(fallback);
        self
    }

    fn to_jobs(&self, post: &RawPost, out: Output) -> Extraction {
        if !out.is_job_post || out.jobs.is_empty() {
            return Extraction::NotAJob;
        }
        let multi = out.jobs.len() > 1;
        let jobs = out
            .jobs
            .into_iter()
            .enumerate()
            .filter(|(_, j)| !j.title.trim().is_empty())
            .map(|(i, o)| {
                // Several roles in one post need distinct external ids.
                let ext = if multi {
                    format!("{}#{i}", post.external_id)
                } else {
                    post.external_id.clone()
                };
                let mut job = Job::new(
                    &post.source,
                    ext,
                    post.url.clone(),
                    text::truncate(&o.title, 140),
                );
                job.company = o.company.or_else(|| post.author.clone());
                job.location = o.location;
                job.remote = o
                    .remote
                    .as_deref()
                    .map(RemoteKind::parse)
                    .unwrap_or_default();
                if o.salary_min.is_some() || o.salary_max.is_some() {
                    job.salary = Some(Salary {
                        min: o.salary_min,
                        max: o.salary_max,
                        currency: o.currency,
                        period: match o.salary_period.as_deref() {
                            Some("hour") => SalaryPeriod::Hour,
                            Some("day") => SalaryPeriod::Day,
                            Some("month") => SalaryPeriod::Month,
                            _ => SalaryPeriod::Year,
                        },
                    });
                }
                job.tags = o.skills.into_iter().map(|s| s.to_lowercase()).collect();
                if let Some(u) = o.apply_url {
                    job.tags.push(format!("apply:{u}"));
                }
                job.description = post.text.clone();
                job.posted_at = post.posted_at;
                job.extraction = ExtractionMethod::Llm;
                job.finalize()
            })
            .collect::<Vec<_>>();
        if jobs.is_empty() {
            Extraction::NotAJob
        } else {
            Extraction::Jobs(jobs)
        }
    }
}

#[async_trait]
impl Extractor for LlmExtractor {
    fn name(&self) -> &'static str {
        "llm"
    }

    async fn extract(&self, post: &RawPost) -> Extraction {
        let input = text::truncate(&post.text, MAX_INPUT_CHARS);
        let key = cache_key(TASK, self.provider.as_ref(), &input);

        let output = match self
            .cache
            .get(&key)
            .and_then(|v| serde_json::from_value::<Output>(v).ok())
        {
            Some(cached) => Ok(cached),
            None => {
                let user = format!(
                    "Source: {}\nAuthor: {}\n\nPost:\n{input}",
                    post.source,
                    post.author.as_deref().unwrap_or("unknown")
                );
                let req = JsonRequest {
                    system: SYSTEM,
                    user: &user,
                    schema_name: "report_jobs",
                    schema: &SCHEMA,
                    max_tokens: MAX_OUTPUT_TOKENS,
                };
                let res = extract::<Output>(self.provider.as_ref(), &req).await;
                if let Ok(out) = &res
                    && let Ok(v) = serde_json::to_value(out)
                {
                    self.cache.put(&key, &v);
                }
                res
            }
        };

        match output {
            Ok(out) => self.to_jobs(post, out),
            Err(e) => {
                tracing::warn!(provider = self.provider.name(), error = %e, "LLM extraction failed");
                match &self.fallback {
                    Some(f) => f.extract(post).await,
                    None => Extraction::NotAJob,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jobhunt_llm::LlmError;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fake {
        calls: AtomicUsize,
        reply: Value,
    }

    #[async_trait]
    impl LlmProvider for Fake {
        fn name(&self) -> &str {
            "fake"
        }
        fn model(&self) -> &str {
            "fake-1"
        }
        async fn complete_json(&self, _: &JsonRequest<'_>) -> Result<Value, LlmError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.reply.clone())
        }
        async fn complete_text(&self, _: &str, _: &str, _: u32) -> Result<String, LlmError> {
            Ok(String::new())
        }
    }

    #[derive(Default)]
    struct MemCache(Mutex<std::collections::HashMap<String, Value>>);
    impl Cache for MemCache {
        fn get(&self, k: &str) -> Option<Value> {
            self.0.lock().unwrap().get(k).cloned()
        }
        fn put(&self, k: &str, v: &Value) {
            self.0.lock().unwrap().insert(k.into(), v.clone());
        }
    }

    #[test]
    fn nullable_fields_use_null_type_schema() {
        assert_eq!(
            SCHEMA["properties"]["jobs"]["items"]["properties"]["company"]["anyOf"][1],
            json!({ "type": "null" })
        );
    }

    #[tokio::test]
    async fn multi_role_post_and_cache() {
        let fake = Arc::new(Fake {
            calls: AtomicUsize::new(0),
            reply: json!({
                "is_job_post": true,
                "jobs": [
                    { "title": "Rust Engineer", "company": "Acme", "location": "Berlin", "remote": "hybrid",
                      "salary_min": 70000, "salary_max": 90000, "currency": "EUR", "salary_period": "year",
                      "apply_url": "https://acme.dev/j/1", "skills": ["Rust", "Tokio"] },
                    { "title": "Designer", "company": "Acme", "location": null, "remote": "remote" }
                ]
            }),
        });
        let ex = LlmExtractor::new(fake.clone(), Arc::new(MemCache::default()));
        let post = RawPost {
            source: "mastodon".into(),
            external_id: "42".into(),
            url: "https://example.social/@acme/42".into(),
            author: Some("acme".into()),
            text: "We're hiring!".into(),
            posted_at: None,
            format_hint: None,
        };
        let Extraction::Jobs(jobs) = ex.extract(&post).await else {
            panic!()
        };
        assert_eq!(jobs.len(), 2);
        assert_ne!(jobs[0].id, jobs[1].id);
        assert_eq!(jobs[0].remote, RemoteKind::Hybrid);
        assert_eq!(
            jobs[0].tags,
            vec!["rust", "tokio", "apply:https://acme.dev/j/1"]
        );

        ex.extract(&post).await;
        assert_eq!(
            fake.calls.load(Ordering::SeqCst),
            1,
            "second call served from cache"
        );
    }
}
