//! SQLite storage with FTS5 full-text search.
//!
//! The API is synchronous; async callers should wrap calls in
//! `tokio::task::spawn_blocking` for large batches. A single `Store` is safe to
//! share between threads (the connection is behind a mutex).

use std::path::Path;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use jobhunt_core::{ExtractionMethod, Job, RemoteKind, Salary};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

const SCHEMA: &str = include_str!("schema.sql");

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid value: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Filters for [`Store::search`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchParams {
    /// Free text; matched against title, company, location, description, tags.
    pub text: Option<String>,
    pub remote: Option<RemoteKind>,
    /// Prefix match on source id, e.g. `"hn"` or `"greenhouse"`.
    pub source: Option<String>,
    pub since: Option<DateTime<Utc>>,
    /// Hide jobs that share a fingerprint with a better-ranked result.
    #[serde(default = "default_true")]
    pub collapse_duplicates: bool,
    pub limit: usize,
    pub offset: usize,
}

fn default_true() -> bool {
    true
}

/// Status of a job in the user's hunt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppStatus {
    Saved,
    Applied,
    Interviewing,
    Offer,
    Rejected,
    Archived,
}

impl AppStatus {
    pub const ALL: [AppStatus; 6] = [
        Self::Saved,
        Self::Applied,
        Self::Interviewing,
        Self::Offer,
        Self::Rejected,
        Self::Archived,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::Applied => "applied",
            Self::Interviewing => "interviewing",
            Self::Offer => "offer",
            Self::Rejected => "rejected",
            Self::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Application {
    pub job: Job,
    pub status: AppStatus,
    pub notes: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Stats {
    pub jobs: i64,
    pub by_source: Vec<(String, i64)>,
    pub applications: i64,
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(dir) = path.as_ref().parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        // A poisoned lock only means another thread panicked mid-call; the
        // connection itself is still usable.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Insert or update jobs. Returns how many were new.
    pub fn upsert_jobs(&self, jobs: &[Job]) -> Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut new = 0;
        {
            let mut exists = tx.prepare_cached("SELECT 1 FROM jobs WHERE id = ?1")?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO jobs (id, source, external_id, url, title, company, location, remote,
                    salary_json, description, tags_json, posted_at, fetched_at, first_seen_at,
                    fingerprint, extraction)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?15)
                 ON CONFLICT(id) DO UPDATE SET
                    url = excluded.url, title = excluded.title, company = excluded.company,
                    location = excluded.location, remote = excluded.remote,
                    salary_json = excluded.salary_json, description = excluded.description,
                    tags_json = excluded.tags_json, posted_at = excluded.posted_at,
                    fetched_at = excluded.fetched_at, fingerprint = excluded.fingerprint,
                    extraction = excluded.extraction",
            )?;
            for j in jobs {
                if !exists.exists(params![j.id])? {
                    new += 1;
                }
                stmt.execute(params![
                    j.id,
                    j.source,
                    j.external_id,
                    j.url,
                    j.title,
                    j.company,
                    j.location,
                    j.remote.as_str(),
                    j.salary.as_ref().map(serde_json::to_string).transpose()?,
                    j.description,
                    serde_json::to_string(&j.tags)?,
                    j.posted_at,
                    j.fetched_at,
                    j.fingerprint,
                    j.extraction.as_str(),
                ])?;
            }
        }
        tx.commit()?;
        Ok(new)
    }

    pub fn get_job(&self, id: &str) -> Result<Option<Job>> {
        let conn = self.conn();
        conn.query_row(
            &format!("SELECT {JOB_COLS} FROM jobs j WHERE j.id = ?1"),
            params![id],
            row_to_job,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Look a job up by id prefix (the CLI prints 8-char ids). Returns `None`
    /// if nothing or more than one job matches.
    pub fn get_job_by_prefix(&self, prefix: &str) -> Result<Option<Job>> {
        if prefix.len() < 4 || !prefix.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {JOB_COLS} FROM jobs j WHERE j.id LIKE ?1 LIMIT 2"
        ))?;
        let mut rows: Vec<Job> = stmt
            .query_map(params![format!("{prefix}%")], row_to_job)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(if rows.len() == 1 { rows.pop() } else { None })
    }

    /// Full-text + filter search, newest first within equal relevance.
    pub fn search(&self, p: &SearchParams) -> Result<Vec<Job>> {
        let limit = if p.limit == 0 { 50 } else { p.limit };
        let mut sql = format!("SELECT {JOB_COLS} FROM jobs j");
        let mut where_: Vec<String> = Vec::new();
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

        let fts = p.text.as_deref().map(fts_query).filter(|q| !q.is_empty());
        if let Some(q) = &fts {
            sql.push_str(" JOIN jobs_fts f ON f.rowid = j.rowid");
            where_.push("jobs_fts MATCH ?".into());
            args.push(Box::new(q.clone()));
        }
        if let Some(r) = p.remote {
            where_.push("j.remote = ?".into());
            args.push(Box::new(r.as_str()));
        }
        if let Some(s) = &p.source {
            where_.push("(j.source = ? OR j.source LIKE ?)".into());
            args.push(Box::new(s.clone()));
            args.push(Box::new(format!("{s}:%")));
        }
        if let Some(since) = p.since {
            where_.push("COALESCE(j.posted_at, j.first_seen_at) >= ?".into());
            args.push(Box::new(since));
        }
        if !where_.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&where_.join(" AND "));
        }
        sql.push_str(if fts.is_some() {
            " ORDER BY bm25(jobs_fts, 10.0, 5.0, 2.0, 1.0, 3.0), COALESCE(j.posted_at, j.first_seen_at) DESC"
        } else {
            " ORDER BY COALESCE(j.posted_at, j.first_seen_at) DESC"
        });
        // Over-fetch when collapsing so the page is still full after dedupe.
        let fetch = if p.collapse_duplicates {
            (limit + p.offset) * 3
        } else {
            limit + p.offset
        };
        sql.push_str(&format!(" LIMIT {fetch}"));

        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(args.iter().map(|b| b.as_ref())),
            row_to_job,
        )?;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for row in rows {
            let job = row?;
            if p.collapse_duplicates && !seen.insert(job.fingerprint.clone()) {
                continue;
            }
            out.push(job);
        }
        Ok(out.into_iter().skip(p.offset).take(limit).collect())
    }

    /// Other sources carrying the same job (same fingerprint).
    pub fn duplicates_of(&self, job: &Job) -> Result<Vec<Job>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {JOB_COLS} FROM jobs j WHERE j.fingerprint = ?1 AND j.id != ?2"
        ))?;
        let rows = stmt.query_map(params![job.fingerprint, job.id], row_to_job)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    // ---- social post bookkeeping ------------------------------------------

    pub fn post_seen(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn()
            .prepare_cached("SELECT 1 FROM seen_posts WHERE id = ?1")?
            .exists(params![id])?)
    }

    pub fn mark_post_seen(&self, id: &str, is_job: bool) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO seen_posts (id, is_job, seen_at) VALUES (?1, ?2, ?3)",
            params![id, is_job, Utc::now()],
        )?;
        Ok(())
    }

    // ---- LLM cache ---------------------------------------------------------

    pub fn cache_get(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let v: Option<String> = self
            .conn()
            .query_row(
                "SELECT value FROM llm_cache WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        v.map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(Into::into)
    }

    pub fn cache_put(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO llm_cache (key, value, created_at) VALUES (?1, ?2, ?3)",
            params![key, value.to_string(), Utc::now()],
        )?;
        Ok(())
    }

    // ---- application tracker ----------------------------------------------

    pub fn set_application(
        &self,
        job_id: &str,
        status: AppStatus,
        notes: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn();
        let n = conn.execute(
            "INSERT INTO applications (job_id, status, notes, updated_at)
             VALUES (?1, ?2, COALESCE(?3, ''), ?4)
             ON CONFLICT(job_id) DO UPDATE SET status = excluded.status,
                notes = COALESCE(?3, applications.notes), updated_at = excluded.updated_at",
            params![job_id, status.as_str(), notes, Utc::now()],
        );
        match n {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(StoreError::Invalid(format!("no job with id {job_id}")))
            }
            other => other.map(|_| ()).map_err(Into::into),
        }
    }

    pub fn remove_application(&self, job_id: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM applications WHERE job_id = ?1",
            params![job_id],
        )?;
        Ok(())
    }

    pub fn applications(&self, status: Option<AppStatus>) -> Result<Vec<Application>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {JOB_COLS}, a.status, a.notes, a.updated_at
             FROM applications a JOIN jobs j ON j.id = a.job_id
             WHERE (?1 IS NULL OR a.status = ?1)
             ORDER BY a.updated_at DESC"
        ))?;
        let rows = stmt.query_map(params![status.map(AppStatus::as_str)], |r| {
            let job = row_to_job(r)?;
            let status: String = r.get(JOB_COL_COUNT)?;
            Ok(Application {
                job,
                status: AppStatus::parse(&status).unwrap_or(AppStatus::Saved),
                notes: r.get(JOB_COL_COUNT + 1)?,
                updated_at: r.get(JOB_COL_COUNT + 2)?,
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    pub fn stats(&self) -> Result<Stats> {
        let conn = self.conn();
        let jobs: i64 = conn.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0))?;
        let applications: i64 =
            conn.query_row("SELECT COUNT(*) FROM applications", [], |r| r.get(0))?;
        let mut stmt = conn.prepare(
            "SELECT CASE WHEN instr(source, ':') > 0 THEN substr(source, 1, instr(source, ':') - 1)
                         ELSE source END AS s, COUNT(*)
             FROM jobs GROUP BY s ORDER BY 2 DESC",
        )?;
        let by_source = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(Stats {
            jobs,
            by_source,
            applications,
        })
    }
}

const JOB_COLS: &str = "j.id, j.source, j.external_id, j.url, j.title, j.company, j.location, j.remote, \
    j.salary_json, j.description, j.tags_json, j.posted_at, j.fetched_at, j.fingerprint, j.extraction";
const JOB_COL_COUNT: usize = 15;

fn row_to_job(r: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    let remote: String = r.get(7)?;
    let salary: Option<String> = r.get(8)?;
    let tags: String = r.get(10)?;
    let extraction: String = r.get(14)?;
    Ok(Job {
        id: r.get(0)?,
        source: r.get(1)?,
        external_id: r.get(2)?,
        url: r.get(3)?,
        title: r.get(4)?,
        company: r.get(5)?,
        location: r.get(6)?,
        remote: RemoteKind::parse(&remote),
        salary: salary.and_then(|s| serde_json::from_str::<Salary>(&s).ok()),
        description: r.get(9)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        posted_at: r.get(11)?,
        fetched_at: r.get(12)?,
        fingerprint: r.get(13)?,
        extraction: ExtractionMethod::parse(&extraction),
    })
}

/// Turn user text into a safe FTS5 query: every token quoted (so operators and
/// punctuation in user input can't cause syntax errors), prefix-matched, ANDed.
fn fts_query(input: &str) -> String {
    input
        .split_whitespace()
        .map(|t| {
            t.chars()
                .filter(|c| c.is_alphanumeric() || *c == '+' || *c == '#')
                .collect::<String>()
        })
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(src: &str, ext: &str, title: &str, company: &str) -> Job {
        let mut j = Job::new(src, ext, format!("https://example.com/{ext}"), title);
        j.company = Some(company.into());
        j.description = "We use Rust and Postgres".into();
        j.finalize()
    }

    #[test]
    fn upsert_counts_new_and_search_finds() {
        let s = Store::open_in_memory().unwrap();
        let a = job("hn", "1", "Senior Rust Engineer", "Acme");
        let b = job("greenhouse:acme", "9", "Senior Rust Engineer", "Acme Inc");
        let mut c = job("lever:foo", "2", "Product Designer", "Foo");
        c.description = "Figma and user research".into();
        assert_eq!(s.upsert_jobs(&[a.clone(), b, c]).unwrap(), 3);
        assert_eq!(s.upsert_jobs(&[a]).unwrap(), 0);

        let p = SearchParams {
            text: Some("rust".into()),
            limit: 10,
            collapse_duplicates: true,
            ..Default::default()
        };
        let hits = s.search(&p).unwrap();
        assert_eq!(hits.len(), 1, "duplicates across sources collapse");

        let p = SearchParams {
            collapse_duplicates: false,
            ..p
        };
        assert_eq!(s.search(&p).unwrap().len(), 2);

        let p = SearchParams {
            source: Some("lever".into()),
            limit: 10,
            ..Default::default()
        };
        assert_eq!(s.search(&p).unwrap().len(), 1);
    }

    #[test]
    fn fts_query_is_safe() {
        assert_eq!(
            fts_query("rust OR \"drop table"),
            "\"rust\"* AND \"OR\"* AND \"drop\"* AND \"table\"*"
        );
        assert_eq!(fts_query("c++ c#"), "\"c++\"* AND \"c#\"*");
        assert_eq!(fts_query("  "), "");
    }

    #[test]
    fn application_tracker_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let j = job("hn", "1", "Rust Dev", "Acme");
        s.upsert_jobs(std::slice::from_ref(&j)).unwrap();
        s.set_application(&j.id, AppStatus::Saved, Some("looks good"))
            .unwrap();
        s.set_application(&j.id, AppStatus::Applied, None).unwrap();
        let apps = s.applications(None).unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].status, AppStatus::Applied);
        assert_eq!(apps[0].notes, "looks good", "notes kept when not provided");
        assert!(s.set_application("nope", AppStatus::Saved, None).is_err());
    }
}
