//! Rule-based extraction. Deliberately conservative: when unsure, say
//! `NotAJob` rather than invent a job — the LLM extractor exists for the rest.

use std::sync::LazyLock;

use async_trait::async_trait;
use jobhunt_core::{ExtractionMethod, Job, RawPost, text};
use regex::Regex;

use crate::{Extraction, Extractor, parse_salary};

pub struct HeuristicExtractor;

/// Words that make a phrase look like a job title.
const ROLE_WORDS: &[&str] = &[
    "engineer",
    "developer",
    "dev",
    "programmer",
    "architect",
    "designer",
    "scientist",
    "analyst",
    "manager",
    "lead",
    "head of",
    "director",
    "researcher",
    "sre",
    "devops",
    "administrator",
    "consultant",
    "specialist",
    "writer",
    "marketer",
    "recruiter",
    "intern",
    "cto",
    "vp",
    "founding",
    "technician",
    "editor",
    "product owner",
    "qa",
    "tester",
    "support",
    "sales",
    "accountant",
];

static HIRING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\[\s*hiring\s*\]|#hiring|#fedihire|\bwe(?:'re| are) hiring\b|\bnow hiring\b|\bis hiring\b|\bjob opening\b|\bopen role|\bjoin our team\b|\blooking for an? \w+ (?:engineer|developer|designer)")
        .unwrap()
});

static SEEKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\[\s*for\s*hire\s*\]|#opentowork|#getfedihired|\bopen to work\b|\blooking for (?:work|a job|my next)|\bhire me\b|\bavailable for hire\b|\bseeking (?:a )?(?:new )?(?:role|position|opportunit)")
        .unwrap()
});

static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://[^\s<>()\]]+").unwrap());

static TITLE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:hiring|looking for|seeking|need)\s+(?:an?\s+|our\s+(?:first|next)\s+)?(?P<t>[A-Za-z0-9+#/ .\-]{3,60}?)(?:\s+(?:to|who|in|at|for|with)\b|[.,!:;(\n]|$)")
        .unwrap()
});

fn looks_like_role(s: &str) -> bool {
    let l = s.to_lowercase();
    ROLE_WORDS.iter().any(|w| {
        l.split(|c: char| !c.is_alphanumeric()).any(|tok| tok == *w)
            || (w.contains(' ') && l.contains(w))
    })
}

fn looks_like_location(s: &str) -> bool {
    let l = s.to_lowercase();
    l.contains("remote")
        || l.contains("onsite")
        || l.contains("on-site")
        || l.contains("hybrid")
        || l.contains("anywhere")
        || l.contains("timezone")
        || l.contains("utc")
        || l.contains("usa")
        || l.contains(", ") // "Berlin, Germany"
}

impl HeuristicExtractor {
    /// HN "Who is hiring" convention: first line `Company | Role | Location | ...`.
    fn hn(&self, post: &RawPost) -> Extraction {
        let first = post
            .text
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        let parts: Vec<&str> = first
            .split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() < 2 {
            return self.generic(post);
        }
        let company = parts[0].to_string();
        let rest = &parts[1..];
        let title = rest
            .iter()
            .find(|p| looks_like_role(p) && !URL.is_match(p))
            .map(|s| s.to_string())
            .unwrap_or_else(|| rest[0].to_string());
        let location = rest
            .iter()
            .find(|p| **p != title && looks_like_location(p) && !URL.is_match(p))
            .map(|s| s.to_string());
        let url = URL
            .find(first)
            .or_else(|| URL.find(&post.text))
            .map(|m| m.as_str().to_string());

        let mut job = Job::new(
            &post.source,
            &post.external_id,
            post.url.clone(),
            text::truncate(&title, 140),
        );
        job.company = Some(text::truncate(&company, 80));
        job.location = location;
        job.salary = parse_salary(first).or_else(|| parse_salary(&post.text));
        job.description = post.text.clone();
        job.posted_at = post.posted_at;
        job.extraction = ExtractionMethod::Heuristic;
        if let Some(u) = url {
            job.tags.push(format!("apply:{u}"));
        }
        Extraction::Jobs(vec![job.finalize()])
    }

    /// Any other social post: must clearly announce hiring and name a role.
    fn generic(&self, post: &RawPost) -> Extraction {
        if SEEKER.is_match(&post.text) || !HIRING.is_match(&post.text) {
            return Extraction::NotAJob;
        }
        let title = TITLE_AFTER
            .captures_iter(&post.text)
            .filter_map(|c| c.name("t").map(|m| m.as_str().trim().to_string()))
            .find(|t| looks_like_role(t));
        let Some(title) = title else {
            return Extraction::NotAJob;
        };

        let mut job = Job::new(&post.source, &post.external_id, post.url.clone(), title);
        job.company = post.author.clone();
        job.location = if post.text.to_lowercase().contains("remote") {
            Some("Remote".into())
        } else {
            None
        };
        job.salary = parse_salary(&post.text);
        job.description = post.text.clone();
        job.posted_at = post.posted_at;
        job.extraction = ExtractionMethod::Heuristic;
        Extraction::Jobs(vec![job.finalize()])
    }
}

#[async_trait]
impl Extractor for HeuristicExtractor {
    fn name(&self) -> &'static str {
        "heuristic"
    }

    async fn extract(&self, post: &RawPost) -> Extraction {
        match post.format_hint.as_deref() {
            Some("hn_who_is_hiring") => self.hn(post),
            _ => self.generic(post),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jobhunt_core::RemoteKind;

    fn post(text: &str, hint: Option<&str>) -> RawPost {
        RawPost {
            source: "t".into(),
            external_id: "1".into(),
            url: "https://news.ycombinator.com/item?id=1".into(),
            author: Some("someone".into()),
            text: text.into(),
            posted_at: None,
            format_hint: hint.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn hn_pipe_format() {
        let p = post(
            "Acme Robotics | Senior Rust Engineer | Remote (US/EU) | $150k-$190k | https://acme.dev/jobs\n\nWe build robots.",
            Some("hn_who_is_hiring"),
        );
        let Extraction::Jobs(jobs) = HeuristicExtractor.extract(&p).await else {
            panic!("expected job")
        };
        let j = &jobs[0];
        assert_eq!(j.company.as_deref(), Some("Acme Robotics"));
        assert_eq!(j.title, "Senior Rust Engineer");
        assert_eq!(j.remote, RemoteKind::Remote);
        assert_eq!(j.salary.as_ref().unwrap().max, Some(190_000.0));
        assert!(j.tags.iter().any(|t| t == "apply:https://acme.dev/jobs"));
    }

    #[tokio::test]
    async fn generic_hiring_post() {
        let p = post(
            "We're hiring a Senior Backend Engineer to work on our Rust API. Remote, €80k-100k. #hiring",
            None,
        );
        let Extraction::Jobs(jobs) = HeuristicExtractor.extract(&p).await else {
            panic!("expected job")
        };
        assert_eq!(jobs[0].title, "Senior Backend Engineer");
        assert_eq!(jobs[0].remote, RemoteKind::Remote);
    }

    #[tokio::test]
    async fn rejects_job_seekers_and_chatter() {
        assert_eq!(
            HeuristicExtractor
                .extract(&post("[FOR HIRE] Rust developer, 5 yrs, hire me!", None))
                .await,
            Extraction::NotAJob
        );
        assert_eq!(
            HeuristicExtractor
                .extract(&post("Rust 2026 edition looks great", None))
                .await,
            Extraction::NotAJob
        );
        assert_eq!(
            HeuristicExtractor
                .extract(&post("#hiring but no role mentioned at all", None))
                .await,
            Extraction::NotAJob
        );
    }
}
