-- jobhunt schema. Applied idempotently on open; bump user_version for migrations.

CREATE TABLE IF NOT EXISTS jobs (
    id            TEXT PRIMARY KEY,
    source        TEXT NOT NULL,
    external_id   TEXT NOT NULL,
    url           TEXT NOT NULL,
    title         TEXT NOT NULL,
    company       TEXT,
    location      TEXT,
    remote        TEXT NOT NULL DEFAULT 'unknown',
    salary_json   TEXT,
    description   TEXT NOT NULL DEFAULT '',
    tags_json     TEXT NOT NULL DEFAULT '[]',
    posted_at     TEXT,
    fetched_at    TEXT NOT NULL,
    first_seen_at TEXT NOT NULL,
    fingerprint   TEXT NOT NULL,
    extraction    TEXT NOT NULL DEFAULT 'structured'
);

CREATE INDEX IF NOT EXISTS jobs_fingerprint ON jobs(fingerprint);
CREATE INDEX IF NOT EXISTS jobs_posted_at ON jobs(posted_at);
CREATE INDEX IF NOT EXISTS jobs_source ON jobs(source);

-- External-content FTS index over jobs; kept in sync by the triggers below.
CREATE VIRTUAL TABLE IF NOT EXISTS jobs_fts USING fts5(
    title, company, location, description, tags,
    content='jobs', content_rowid='rowid',
    tokenize='porter unicode61'
);

CREATE TRIGGER IF NOT EXISTS jobs_ai AFTER INSERT ON jobs BEGIN
    INSERT INTO jobs_fts(rowid, title, company, location, description, tags)
    VALUES (new.rowid, new.title, new.company, new.location, new.description, new.tags_json);
END;

CREATE TRIGGER IF NOT EXISTS jobs_ad AFTER DELETE ON jobs BEGIN
    INSERT INTO jobs_fts(jobs_fts, rowid, title, company, location, description, tags)
    VALUES ('delete', old.rowid, old.title, old.company, old.location, old.description, old.tags_json);
END;

CREATE TRIGGER IF NOT EXISTS jobs_au AFTER UPDATE ON jobs BEGIN
    INSERT INTO jobs_fts(jobs_fts, rowid, title, company, location, description, tags)
    VALUES ('delete', old.rowid, old.title, old.company, old.location, old.description, old.tags_json);
    INSERT INTO jobs_fts(rowid, title, company, location, description, tags)
    VALUES (new.rowid, new.title, new.company, new.location, new.description, new.tags_json);
END;

-- Job-hunting tracker: one row per job the user has acted on.
CREATE TABLE IF NOT EXISTS applications (
    job_id     TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
    status     TEXT NOT NULL,          -- saved | applied | interviewing | offer | rejected | archived
    notes      TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL
);

-- Cache of LLM results keyed by a hash of (task, model, input) so the same
-- post seen on five platforms is only paid for once.
CREATE TABLE IF NOT EXISTS llm_cache (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    created_at TEXT NOT NULL
);

-- Social posts already processed (job or not), so they are not re-extracted.
CREATE TABLE IF NOT EXISTS seen_posts (
    id         TEXT PRIMARY KEY,       -- Job::make_id(source, external_id)
    is_job     INTEGER NOT NULL,
    seen_at    TEXT NOT NULL
);
