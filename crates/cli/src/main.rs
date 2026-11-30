//! `jobhunt` — self-hosted job search across job boards and social platforms.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use jobhunt_core::{Job, Query, RemoteKind, SalaryPeriod, text};
use jobhunt_engine::{Config, Engine, EngineOptions, config};
use jobhunt_store::{AppStatus, SearchParams};

#[derive(Parser)]
#[command(
    name = "jobhunt",
    version,
    about = "Find jobs from the last 30 days across job boards and social platforms."
)]
struct Cli {
    /// Config file.
    #[arg(short, long, global = true, default_value = config::DEFAULT_CONFIG_FILE, env = "JOBHUNT_CONFIG")]
    config: PathBuf,
    /// Never call an LLM, even if one is configured.
    #[arg(long, global = true)]
    no_llm: bool,
    /// Machine-readable output.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write an example jobhunt.toml to get started.
    Init {
        #[arg(long)]
        force: bool,
    },
    /// List enabled sources and what they need.
    Sources,
    /// Fetch new jobs from all (or selected) sources.
    Fetch {
        /// Only these source ids (repeatable), e.g. -s hn -s greenhouse.
        #[arg(short, long = "source")]
        sources: Vec<String>,
        /// Keywords passed to sources that support server-side search.
        #[arg(short, long)]
        keywords: Vec<String>,
        #[arg(long)]
        since: Option<u32>,
    },
    /// Search stored jobs.
    Search {
        /// Free text, e.g. "rust backend".
        text: Vec<String>,
        #[arg(long)]
        remote: bool,
        #[arg(short, long)]
        source: Option<String>,
        /// Only jobs posted in the last N days.
        #[arg(long)]
        since: Option<u32>,
        #[arg(short = 'n', long, default_value_t = 25)]
        limit: usize,
        /// Show every copy of a job instead of collapsing cross-posts.
        #[arg(long)]
        all: bool,
    },
    /// Show one job in full.
    Show { id: String },
    /// Track a job in your hunt: saved | applied | interviewing | offer | rejected | archived.
    Track {
        id: String,
        status: String,
        #[arg(short, long)]
        note: Option<String>,
    },
    /// Stop tracking a job.
    Untrack { id: String },
    /// Your application board.
    Board {
        #[arg(long)]
        status: Option<String>,
    },
    /// Score jobs against your résumé with the `match` LLM profile.
    Match {
        /// Plain-text or Markdown résumé.
        #[arg(short, long)]
        resume: PathBuf,
        /// Filter which jobs to score (same as `search`).
        text: Vec<String>,
        #[arg(long)]
        remote: bool,
        #[arg(short = 'n', long, default_value_t = 15)]
        limit: usize,
    },
    /// Check that an LLM profile is reachable.
    LlmTest { profile: String },
    /// Database statistics.
    Stats,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("JOBHUNT_LOG")
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    if let Cmd::Init { force } = cli.cmd {
        return init(&cli.config, force);
    }
    let cfg = Config::load(&cli.config, false)?;
    let engine = Engine::new(cfg, EngineOptions { no_llm: cli.no_llm })?;

    match cli.cmd {
        Cmd::Init { .. } => unreachable!(),
        Cmd::Sources => {
            let sources = engine.sources();
            if cli.json {
                return print_json(&sources);
            }
            println!("{:<11} {:<10} {:<5} NOTES", "ID", "KIND", "KEY");
            for s in sources {
                let kind = format!("{:?}", s.kind).to_lowercase();
                println!(
                    "{:<11} {:<10} {:<5} {}",
                    s.id,
                    kind,
                    if s.needs_key { "yes" } else { "no" },
                    s.notes
                );
            }
            println!("\nextractor: {}", engine.extractor_name());
        }
        Cmd::Fetch {
            sources,
            keywords,
            since,
        } => {
            let mut q = engine.default_query();
            q.keywords = keywords;
            if let Some(d) = since {
                q.since_days = d;
            }
            fetch(&engine, &q, &sources, cli.json).await?;
        }
        Cmd::Search {
            text,
            remote,
            source,
            since,
            limit,
            all,
        } => {
            let jobs = engine
                .store
                .search(&search_params(&text, remote, source, since, limit, !all))?;
            if cli.json {
                return print_json(&jobs);
            }
            if jobs.is_empty() {
                println!("No jobs found. Run `jobhunt fetch` first, or broaden the search.");
            }
            for j in &jobs {
                print_job_line(j);
            }
        }
        Cmd::Show { id } => {
            let job = find_job(&engine, &id)?;
            if cli.json {
                return print_json(&job);
            }
            print_job_full(&job);
            let dups = engine.store.duplicates_of(&job)?;
            if !dups.is_empty() {
                println!("\nAlso posted on:");
                for d in dups {
                    println!("  {} {}", d.source, d.url);
                }
            }
        }
        Cmd::Track { id, status, note } => {
            let job = find_job(&engine, &id)?;
            let Some(st) = AppStatus::parse(&status) else {
                bail!("unknown status `{status}`; use one of: {}", status_names());
            };
            engine.store.set_application(&job.id, st, note.as_deref())?;
            println!("{} → {}  ({})", short(&job.id), st.as_str(), job.title);
        }
        Cmd::Untrack { id } => {
            let job = find_job(&engine, &id)?;
            engine.store.remove_application(&job.id)?;
            println!("untracked {}", short(&job.id));
        }
        Cmd::Board { status } => {
            let st =
                match status.as_deref() {
                    Some(s) => Some(AppStatus::parse(s).with_context(|| {
                        format!("unknown status; use one of: {}", status_names())
                    })?),
                    None => None,
                };
            let apps = engine.store.applications(st)?;
            if cli.json {
                return print_json(&apps);
            }
            for s in AppStatus::ALL {
                let in_col: Vec<_> = apps.iter().filter(|a| a.status == s).collect();
                if in_col.is_empty() {
                    continue;
                }
                println!("\n{} ({})", s.as_str().to_uppercase(), in_col.len());
                for a in in_col {
                    let note = if a.notes.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", a.notes)
                    };
                    println!(
                        "  {}  {} @ {}{note}",
                        short(&a.job.id),
                        a.job.title,
                        a.job.company.as_deref().unwrap_or("?")
                    );
                }
            }
            if apps.is_empty() {
                println!("Nothing tracked yet. Try `jobhunt track <id> saved`.");
            }
        }
        Cmd::Match {
            resume,
            text,
            remote,
            limit,
        } => {
            let Some(provider) = engine.match_provider() else {
                bail!(
                    "no LLM for matching: set `[llm] match = \"<profile>\"` in {} and export its API key",
                    cli.config.display()
                );
            };
            let resume = std::fs::read_to_string(&resume)
                .with_context(|| format!("reading {}", resume.display()))?;
            let jobs = engine
                .store
                .search(&search_params(&text, remote, None, None, limit, true))?;
            if jobs.is_empty() {
                bail!("no jobs to score — run `jobhunt fetch` or broaden the filter");
            }
            eprintln!("Scoring {} jobs with {}…", jobs.len(), provider.name());
            let results = jobhunt_engine::match_jobs(
                provider.as_ref(),
                &resume,
                &jobs,
                engine.config.defaults.extract_concurrency,
            )
            .await;
            if cli.json {
                return print_json(&results);
            }
            for r in results {
                let Some(j) = jobs.iter().find(|j| j.id == r.job_id) else {
                    continue;
                };
                println!(
                    "\n[{:>3}] {}  {} @ {}",
                    r.score,
                    short(&j.id),
                    j.title,
                    j.company.as_deref().unwrap_or("?")
                );
                for reason in &r.reasons {
                    println!("      + {reason}");
                }
                for gap in &r.gaps {
                    println!("      - {gap}");
                }
            }
        }
        Cmd::LlmTest { profile } => {
            let http = jobhunt_core::FetchContext::new(&engine.config.http.user_agent)?.http;
            let p = engine.config.llm.build(&profile, &http)?;
            let schema = serde_json::json!({
                "type": "object", "properties": { "ok": { "type": "boolean" } }, "required": ["ok"]
            });
            let req = jobhunt_llm::JsonRequest {
                system: "You are a health check.",
                user: "Reply with ok = true.",
                schema_name: "health",
                schema: &schema,
                max_tokens: 2_000,
            };
            let started = std::time::Instant::now();
            let v = p.complete_json(&req).await?;
            println!(
                "{} ({}) answered {v} in {:.1}s",
                p.name(),
                p.model(),
                started.elapsed().as_secs_f32()
            );
        }
        Cmd::Stats => {
            let s = engine.store.stats()?;
            if cli.json {
                return print_json(&s);
            }
            println!("jobs: {}   tracked: {}", s.jobs, s.applications);
            for (src, n) in s.by_source {
                println!("  {src:<12} {n}");
            }
        }
    }
    Ok(())
}

fn init(path: &PathBuf, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} already exists (use --force to overwrite)",
            path.display()
        );
    }
    std::fs::write(path, config::EXAMPLE_CONFIG)?;
    println!(
        "Wrote {}. Next:\n  jobhunt sources\n  jobhunt fetch\n  jobhunt search rust",
        path.display()
    );
    Ok(())
}

async fn fetch(engine: &Engine, q: &Query, only: &[String], json: bool) -> Result<()> {
    let known: Vec<_> = engine.sources().iter().map(|s| s.id).collect();
    if let Some(bad) = only.iter().find(|o| !known.contains(&o.as_str())) {
        bail!(
            "source `{bad}` is not enabled; enabled: {}",
            known.join(", ")
        );
    }
    eprintln!(
        "Fetching from {} source(s), last {} days, extractor: {}…",
        if only.is_empty() {
            known.len()
        } else {
            only.len()
        },
        q.since_days,
        engine.extractor_name()
    );
    let report = engine.run(q, only).await;
    if json {
        return print_json(&report);
    }
    println!(
        "{:<11} {:>7} {:>7} {:>6} {:>5}  TIME",
        "SOURCE", "FETCHED", "POSTS", "JOBS", "NEW"
    );
    for r in &report.sources {
        println!(
            "{:<11} {:>7} {:>7} {:>6} {:>5}  {:.1}s{}",
            r.source,
            r.fetched,
            r.posts_examined,
            r.jobs,
            r.new_jobs,
            r.duration_ms as f64 / 1000.0,
            r.error
                .as_deref()
                .map(|e| format!("  ⚠ {}", text::truncate(e, 120)))
                .unwrap_or_default()
        );
    }
    println!(
        "\n{} new job(s). Try `jobhunt search <keywords>`.",
        report.total_new
    );
    Ok(())
}

fn search_params(
    text: &[String],
    remote: bool,
    source: Option<String>,
    since: Option<u32>,
    limit: usize,
    collapse: bool,
) -> SearchParams {
    SearchParams {
        text: (!text.is_empty()).then(|| text.join(" ")),
        remote: remote.then_some(RemoteKind::Remote),
        source,
        since: since.map(|d| chrono::Utc::now() - chrono::Duration::days(i64::from(d))),
        collapse_duplicates: collapse,
        limit,
        offset: 0,
    }
}

/// Accept a full id or a unique prefix (ids are printed shortened).
fn find_job(engine: &Engine, id: &str) -> Result<Job> {
    if let Some(j) = engine.store.get_job(id)? {
        return Ok(j);
    }
    engine
        .store
        .get_job_by_prefix(id)?
        .with_context(|| format!("no unique job matching `{id}`"))
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn status_names() -> String {
    AppStatus::ALL
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn fmt_salary(j: &Job) -> String {
    let Some(s) = &j.salary else {
        return String::new();
    };
    let cur = s.currency.as_deref().unwrap_or("");
    let k = |v: f64| {
        if v >= 10_000.0 {
            format!("{:.0}k", v / 1000.0)
        } else {
            format!("{v:.0}")
        }
    };
    let range = match (s.min, s.max) {
        (Some(a), Some(b)) if a != b => format!("{}–{}", k(a), k(b)),
        (Some(a), _) | (None, Some(a)) => k(a),
        _ => return String::new(),
    };
    let per = match s.period {
        SalaryPeriod::Hour => "/h",
        SalaryPeriod::Day => "/day",
        SalaryPeriod::Month => "/mo",
        SalaryPeriod::Year => "",
    };
    format!(" {cur}{range}{per}").replace("USD", "$")
}

fn print_job_line(j: &Job) {
    let when = j
        .posted_at
        .map(|d| d.format("%b %d").to_string())
        .unwrap_or_else(|| "      ".into());
    let remote = match j.remote {
        RemoteKind::Remote => " [remote]",
        RemoteKind::Hybrid => " [hybrid]",
        _ => "",
    };
    println!(
        "{}  {when}  {} @ {}{remote}{}  ({})",
        short(&j.id),
        text::truncate(&j.title, 60),
        text::truncate(j.company.as_deref().unwrap_or("?"), 30),
        fmt_salary(j),
        j.source
    );
}

fn print_job_full(j: &Job) {
    println!(
        "{}\n{}",
        j.title,
        "─".repeat(j.title.chars().count().min(80))
    );
    println!("Company:  {}", j.company.as_deref().unwrap_or("?"));
    println!(
        "Location: {} ({})",
        j.location.as_deref().unwrap_or("?"),
        j.remote.as_str()
    );
    if !fmt_salary(j).is_empty() {
        println!("Salary:  {}", fmt_salary(j));
    }
    if let Some(d) = j.posted_at {
        println!("Posted:   {}", d.format("%Y-%m-%d"));
    }
    println!(
        "Source:   {} ({} extraction)",
        j.source,
        j.extraction.as_str()
    );
    println!("URL:      {}", j.url);
    if let Some(apply) = j.tags.iter().find_map(|t| t.strip_prefix("apply:")) {
        println!("Apply:    {apply}");
    }
    let tags: Vec<_> = j.tags.iter().filter(|t| !t.contains(':')).collect();
    if !tags.is_empty() {
        println!(
            "Tags:     {}",
            tags.iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    println!("ID:       {}\n\n{}", j.id, j.description);
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}
