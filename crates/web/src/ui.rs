//! Leptos components rendered to HTML on the server.
//!
//! Everything interpolated with `{…}` is HTML-escaped by Leptos. External URLs
//! go through [`safe_href`] so a hostile job post can't inject `javascript:` links.

use jobhunt_core::{Job, RemoteKind, SalaryPeriod, text};
use jobhunt_store::{AppStatus, Application};
use leptos::prelude::*;

use crate::SearchQuery;

pub const CSS: &str = include_str!("style.css");

/// Render a component tree to a complete HTML document.
fn document(title: &str, body: impl IntoView + 'static) -> String {
    let title = format!("{title} · jobhunt");
    let owner = Owner::new();
    let html = owner.with(|| {
        view! {
            <html lang="en">
                <head>
                    <meta charset="utf-8"/>
                    <meta name="viewport" content="width=device-width, initial-scale=1"/>
                    <meta name="color-scheme" content="light dark"/>
                    <title>{title}</title>
                    <link rel="stylesheet" href="/style.css"/>
                </head>
                <body>
                    <header class="top">
                        <a class="brand" href="/">"jobhunt"</a>
                        <nav>
                            <a href="/">"Search"</a>
                            <a href="/board">"My board"</a>
                        </nav>
                    </header>
                    <main>{body}</main>
                    <footer>"Self-hosted · your data stays on this machine"</footer>
                </body>
            </html>
        }
        .to_html()
    });
    format!("<!DOCTYPE html>{html}")
}

/// Only http(s) URLs become links.
fn safe_href(url: &str) -> Option<String> {
    let u = url.trim();
    (u.starts_with("https://") || u.starts_with("http://")).then(|| u.to_string())
}

fn apply_url(job: &Job) -> Option<String> {
    job.tags
        .iter()
        .find_map(|t| t.strip_prefix("apply:"))
        .and_then(safe_href)
}

pub fn salary_text(job: &Job) -> Option<String> {
    let s = job.salary.as_ref()?;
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
        _ => return None,
    };
    let cur = match s.currency.as_deref() {
        Some("USD") => "$".to_string(),
        Some("EUR") => "€".to_string(),
        Some("GBP") => "£".to_string(),
        Some(c) => format!("{c} "),
        None => String::new(),
    };
    let per = match s.period {
        SalaryPeriod::Hour => "/h",
        SalaryPeriod::Day => "/day",
        SalaryPeriod::Month => "/mo",
        SalaryPeriod::Year => "",
    };
    Some(format!("{cur}{range}{per}"))
}

fn remote_badge(r: RemoteKind) -> Option<&'static str> {
    match r {
        RemoteKind::Remote => Some("Remote"),
        RemoteKind::Hybrid => Some("Hybrid"),
        RemoteKind::Onsite => Some("On-site"),
        RemoteKind::Unknown => None,
    }
}

fn source_label(source: &str) -> String {
    let base = source.split(':').next().unwrap_or(source);
    match base {
        "hn" => "Hacker News".into(),
        "remoteok" => "Remote OK".into(),
        "arbeitnow" => "Arbeitnow".into(),
        "mastodon" => "Mastodon".into(),
        "bluesky" => "Bluesky".into(),
        "reddit" => "Reddit".into(),
        "adzuna" => "Adzuna".into(),
        "greenhouse" | "lever" | "ashby" => {
            let mut s = base.to_string();
            s[..1].make_ascii_uppercase();
            s
        }
        other => other.into(),
    }
}

#[component]
fn TrackButtons(job_id: String, current: Option<AppStatus>, back: String) -> impl IntoView {
    let options = AppStatus::ALL.map(|s| {
        let selected = current == Some(s);
        view! { <option value=s.as_str() selected=selected>{s.as_str()}</option> }
    });
    let label = if current.is_some() { "Update" } else { "Track" };
    view! {
        <form class="track" method="post" action="/track">
            <input type="hidden" name="id" value=job_id/>
            <input type="hidden" name="back" value=back/>
            <select name="status" aria-label="Status">{options.into_iter().collect_view()}</select>
            <button type="submit">{label}</button>
        </form>
    }
}

#[component]
fn JobCard(job: Job, tracked: Option<AppStatus>, back: String) -> impl IntoView {
    let salary = salary_text(&job);
    let remote = remote_badge(job.remote);
    let posted = job.posted_at.map(|d| d.format("%b %-d").to_string());
    let detail = format!("/job/{}", job.id);
    let snippet = text::truncate(&text::squash_whitespace(&job.description), 220);
    view! {
        <article class="card">
            <div class="card-head">
                <h2><a href=detail>{job.title.clone()}</a></h2>
                {tracked.map(|s| view! { <span class="pill tracked">{s.as_str()}</span> })}
            </div>
            <p class="meta">
                <strong>{job.company.clone().unwrap_or_else(|| "Unknown company".into())}</strong>
                {job.location.clone().map(|l| view! { <span>" · " {l}</span> })}
                {remote.map(|r| view! { <span class="pill">{r}</span> })}
                {salary.map(|s| view! { <span class="pill money">{s}</span> })}
            </p>
            <p class="snippet">{snippet}</p>
            <div class="card-foot">
                <span class="src">{source_label(&job.source)} {posted.map(|p| format!(" · {p}"))}</span>
                <TrackButtons job_id=job.id.clone() current=tracked back=back/>
            </div>
        </article>
    }
}

pub fn search_page(
    q: &SearchQuery,
    jobs: Vec<Job>,
    tracked: &[Application],
    sources: &[String],
    total: i64,
) -> String {
    let status_of = |id: &str| tracked.iter().find(|a| a.job.id == id).map(|a| a.status);
    let back = format!(
        "/?q={}&remote={}&source={}",
        url_encode(&q.q),
        q.remote.clone().unwrap_or_default(),
        q.source.clone().unwrap_or_default()
    );
    let page = q.page.unwrap_or(0);
    let has_more = jobs.len() == crate::PAGE_SIZE;
    let count = jobs.len();
    let cards = jobs
        .into_iter()
        .map(|j| {
            let st = status_of(&j.id);
            view! { <JobCard job=j tracked=st back=back.clone()/> }
        })
        .collect_view();
    let source_opts = sources
        .iter()
        .map(|s| {
            let sel = q.source.as_deref() == Some(s.as_str());
            view! { <option value=s.clone() selected=sel>{source_label(s)}</option> }
        })
        .collect_view();
    let remote_checked = q.remote.as_deref().is_some_and(|r| !r.is_empty());
    let next = has_more.then(|| {
        format!(
            "/?q={}&remote={}&source={}&page={}",
            url_encode(&q.q),
            q.remote.clone().unwrap_or_default(),
            q.source.clone().unwrap_or_default(),
            page + 1
        )
    });
    let flash = q
        .fetched
        .map(|n| format!("Fetch finished: {n} new job(s)."));
    let empty_db = total == 0;

    document(
        "Search",
        view! {
            {flash.map(|f| view! { <p class="flash">{f}</p> })}
            <form class="search" method="get" action="/">
                <input type="search" name="q" value=q.q.clone() placeholder="rust, designer, data engineer…" autofocus=true aria-label="Search jobs"/>
                <label class="check"><input type="checkbox" name="remote" value="1" checked=remote_checked/>" Remote"</label>
                <select name="source" aria-label="Source">
                    <option value="">"All sources"</option>
                    {source_opts}
                </select>
                <button type="submit">"Search"</button>
            </form>
            <form class="fetch" method="post" action="/fetch">
                <span class="muted">{format!("{total} jobs stored")}</span>
                <button type="submit" class="secondary">"Fetch new jobs"</button>
            </form>
            {empty_db.then(|| view! {
                <p class="empty">"No jobs yet. Click " <b>"Fetch new jobs"</b> " (or run " <code>"jobhunt fetch"</code> ")."</p>
            })}
            {(!empty_db && count == 0).then(|| view! { <p class="empty">"No matches. Try fewer words."</p> })}
            <section class="results">{cards}</section>
            {next.map(|href| view! { <p class="more"><a href=href>"More results →"</a></p> })}
        },
    )
}

pub fn job_page(job: Job, dups: Vec<Job>, app: Option<Application>) -> String {
    let title = job.title.clone();
    let salary = salary_text(&job);
    let remote = remote_badge(job.remote);
    let link = safe_href(&job.url);
    let apply = apply_url(&job);
    let posted = job.posted_at.map(|d| d.format("%Y-%m-%d").to_string());
    let tags: Vec<String> = job
        .tags
        .iter()
        .filter(|t| !t.contains(':'))
        .cloned()
        .collect();
    let back = format!("/job/{}", job.id);
    let note = app
        .as_ref()
        .map(|a| a.notes.clone())
        .filter(|n| !n.is_empty());
    let status = app.map(|a| a.status);
    let also = dups
        .into_iter()
        .map(|d| {
            let href = safe_href(&d.url);
            view! { <li>{source_label(&d.source)} ": " {href.map(|h| view! { <a href=h.clone() rel="noopener noreferrer" target="_blank">{h.clone()}</a> })}</li> }
        })
        .collect_view();

    document(
        &title,
        view! {
            <article class="detail">
                <h1>{job.title.clone()}</h1>
                <p class="meta">
                    <strong>{job.company.clone().unwrap_or_else(|| "Unknown company".into())}</strong>
                    {job.location.clone().map(|l| view! { <span>" · " {l}</span> })}
                    {remote.map(|r| view! { <span class="pill">{r}</span> })}
                    {salary.map(|s| view! { <span class="pill money">{s}</span> })}
                </p>
                <p class="actions">
                    {apply.map(|h| view! { <a class="button" href=h rel="noopener noreferrer" target="_blank">"Apply"</a> })}
                    {link.map(|h| view! { <a class="button secondary" href=h rel="noopener noreferrer" target="_blank">{format!("View on {}", source_label(&job.source))}</a> })}
                </p>
                <TrackButtons job_id=job.id.clone() current=status back=back.clone()/>
                <form class="note" method="post" action="/track">
                    <input type="hidden" name="id" value=job.id.clone()/>
                    <input type="hidden" name="back" value=back/>
                    <input type="hidden" name="status" value=status.unwrap_or(AppStatus::Saved).as_str()/>
                    <input type="text" name="note" value=note.unwrap_or_default() placeholder="Private note (recruiter, deadline…)" aria-label="Note"/>
                    <button type="submit" class="secondary">"Save note"</button>
                </form>
                <p class="muted">
                    {format!("{} · {} extraction", source_label(&job.source), job.extraction.as_str())}
                    {posted.map(|p| format!(" · posted {p}"))}
                </p>
                {(!tags.is_empty()).then(|| view! { <p class="tags">{tags.into_iter().map(|t| view! { <span class="pill">{t}</span> }).collect_view()}</p> })}
                <pre class="desc">{job.description.clone()}</pre>
                <h3>"Also posted on"</h3>
                <ul>{also}</ul>
            </article>
        },
    )
}

pub fn board_page(apps: Vec<Application>) -> String {
    let empty = apps.is_empty();
    let columns = AppStatus::ALL
        .into_iter()
        .filter(|s| *s != AppStatus::Archived)
        .map(|s| {
            let items: Vec<_> = apps.iter().filter(|a| a.status == s).cloned().collect();
            let n = items.len();
            let rows = items
                .into_iter()
                .map(|a| {
                    let href = format!("/job/{}", a.job.id);
                    let note = (!a.notes.is_empty()).then(|| a.notes.clone());
                    view! {
                        <li class="board-item">
                            <a href=href>{a.job.title.clone()}</a>
                            <span class="muted">{a.job.company.clone().unwrap_or_default()}</span>
                            {note.map(|n| view! { <span class="note-text">{n}</span> })}
                            <TrackButtons job_id=a.job.id.clone() current=Some(a.status) back="/board".to_string()/>
                        </li>
                    }
                })
                .collect_view();
            view! {
                <section class="column">
                    <h2>{format!("{} ({n})", s.as_str())}</h2>
                    <ul>{rows}</ul>
                </section>
            }
        })
        .collect_view();
    document(
        "My board",
        view! {
            <h1>"My job hunt"</h1>
            {empty.then(|| view! { <p class="empty">"Nothing tracked yet. Use " <b>"Track"</b> " on any job."</p> })}
            <div class="board">{columns}</div>
        },
    )
}

pub fn error_page(title: &str, detail: &str) -> String {
    let (t, d) = (title.to_string(), detail.to_string());
    document(
        title,
        view! { <h1>{t}</h1><p>{d}</p><p><a href="/">"Back to search"</a></p> },
    )
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
