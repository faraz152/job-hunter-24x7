//! `jobhunt-web` — the self-hosted web UI.
//!
//! Server-rendered Leptos components behind axum, using plain HTML forms:
//! no JavaScript, no wasm, tiny pages. Binds to localhost by default because
//! there is no authentication — it's your personal job-hunt database.

mod ui;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use clap::Parser;
use jobhunt_core::RemoteKind;
use jobhunt_engine::{Config, Engine, EngineOptions, config};
use jobhunt_store::{AppStatus, SearchParams};
use serde::Deserialize;

#[derive(Parser)]
#[command(name = "jobhunt-web", version, about = "Web UI for jobhunt.")]
struct Args {
    #[arg(short, long, default_value = config::DEFAULT_CONFIG_FILE, env = "JOBHUNT_CONFIG")]
    config: PathBuf,
    /// Address to listen on. Keep it on localhost unless you add auth in front.
    #[arg(short, long, default_value = "127.0.0.1:3000", env = "JOBHUNT_ADDR")]
    addr: SocketAddr,
    #[arg(long)]
    no_llm: bool,
}

type AppState = Arc<Engine>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("JOBHUNT_LOG")
                .unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();
    let cfg = Config::load(&args.config, false)?;
    let engine = Arc::new(Engine::new(
        cfg,
        EngineOptions {
            no_llm: args.no_llm,
        },
    )?);

    if !args.addr.ip().is_loopback() {
        tracing::warn!(
            "listening on {} — jobhunt-web has no authentication; put it behind a proxy with auth",
            args.addr
        );
    }
    let listener = tokio::net::TcpListener::bind(args.addr).await?;
    tracing::info!("jobhunt-web on http://{}", args.addr);
    axum::serve(listener, router(engine)).await?;
    Ok(())
}

pub fn router(engine: AppState) -> Router {
    Router::new()
        .route("/", get(search_page))
        .route("/job/{id}", get(job_page))
        .route("/board", get(board_page))
        .route("/track", post(track))
        .route("/fetch", post(fetch))
        .route("/api/jobs", get(api_jobs))
        .route(
            "/style.css",
            get(|| async { ([(header::CONTENT_TYPE, "text/css")], ui::CSS) }),
        )
        .with_state(engine)
}

#[derive(Debug, Default, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub since: Option<u32>,
    #[serde(default)]
    pub page: Option<usize>,
    /// Shown after a fetch run: "N new jobs".
    #[serde(default)]
    pub fetched: Option<usize>,
}

const PAGE_SIZE: usize = 30;

fn to_params(q: &SearchQuery) -> SearchParams {
    SearchParams {
        text: Some(q.q.trim().to_string()).filter(|t| !t.is_empty()),
        remote: q
            .remote
            .as_deref()
            .filter(|r| !r.is_empty())
            .map(|_| RemoteKind::Remote),
        source: q.source.clone().filter(|s| !s.is_empty()),
        since: q
            .since
            .filter(|d| *d > 0)
            .map(|d| chrono::Utc::now() - chrono::Duration::days(i64::from(d))),
        collapse_duplicates: true,
        limit: PAGE_SIZE,
        offset: q.page.unwrap_or(0) * PAGE_SIZE,
    }
}

fn server_error(e: impl std::fmt::Display) -> Response {
    tracing::error!("{e}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Html(ui::error_page("Something went wrong", &e.to_string())),
    )
        .into_response()
}

async fn search_page(State(engine): State<AppState>, Query(q): Query<SearchQuery>) -> Response {
    let jobs = match engine.store.search(&to_params(&q)) {
        Ok(j) => j,
        Err(e) => return server_error(e),
    };
    let tracked = engine.store.applications(None).unwrap_or_default();
    let stats = engine.store.stats().unwrap_or_default();
    let sources: Vec<String> = stats.by_source.iter().map(|(s, _)| s.clone()).collect();
    Html(ui::search_page(&q, jobs, &tracked, &sources, stats.jobs)).into_response()
}

async fn job_page(State(engine): State<AppState>, Path(id): Path<String>) -> Response {
    let job = match engine.store.get_job(&id) {
        Ok(Some(j)) => j,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Html(ui::error_page("Not found", "No job with that id.")),
            )
                .into_response();
        }
        Err(e) => return server_error(e),
    };
    let dups = engine.store.duplicates_of(&job).unwrap_or_default();
    let app = engine
        .store
        .applications(None)
        .unwrap_or_default()
        .into_iter()
        .find(|a| a.job.id == job.id);
    Html(ui::job_page(job, dups, app)).into_response()
}

async fn board_page(State(engine): State<AppState>) -> Response {
    match engine.store.applications(None) {
        Ok(apps) => Html(ui::board_page(apps)).into_response(),
        Err(e) => server_error(e),
    }
}

#[derive(Deserialize)]
struct TrackForm {
    id: String,
    status: String,
    #[serde(default)]
    note: Option<String>,
    /// Where to go afterwards; only same-site paths are honoured.
    #[serde(default)]
    back: Option<String>,
}

async fn track(State(engine): State<AppState>, Form(f): Form<TrackForm>) -> Response {
    let result = if f.status == "untrack" {
        engine.store.remove_application(&f.id)
    } else {
        let Some(status) = AppStatus::parse(&f.status) else {
            return (
                StatusCode::BAD_REQUEST,
                Html(ui::error_page("Bad status", &f.status)),
            )
                .into_response();
        };
        let note = f.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
        engine.store.set_application(&f.id, status, note)
    };
    if let Err(e) = result {
        return server_error(e);
    }
    Redirect::to(&safe_back(f.back.as_deref())).into_response()
}

/// Prevent open redirects: only relative paths on this site.
fn safe_back(back: Option<&str>) -> String {
    match back {
        Some(b) if b.starts_with('/') && !b.starts_with("//") && !b.contains('\\') => b.to_string(),
        _ => "/".into(),
    }
}

async fn fetch(State(engine): State<AppState>) -> Response {
    let query = engine.default_query();
    let report = engine.run(&query, &[]).await;
    for s in report.sources.iter().filter(|s| s.error.is_some()) {
        tracing::warn!(
            source = s.source,
            error = s.error.as_deref().unwrap_or(""),
            "source failed"
        );
    }
    Redirect::to(&format!("/?fetched={}", report.total_new)).into_response()
}

/// JSON API for scripts and future frontends: same parameters as `/`.
async fn api_jobs(State(engine): State<AppState>, Query(q): Query<SearchQuery>) -> Response {
    match engine.store.search(&to_params(&q)) {
        Ok(jobs) => axum::Json(jobs).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use jobhunt_core::Job;
    use jobhunt_store::Store;
    use tower::ServiceExt;

    fn app() -> (Router, Arc<Engine>) {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let mut j = Job::new("hn", "1", "javascript:alert(1)", "Rust <Engineer>");
        j.company = Some("Acme".into());
        let mut k = Job::new(
            "lever:acme",
            "2",
            "https://jobs.lever.co/acme/2",
            "Designer",
        );
        k.company = Some("Acme".into());
        store.upsert_jobs(&[j.finalize(), k.finalize()]).unwrap();
        let engine = Arc::new(
            Engine::with_connectors(
                Config::default(),
                store,
                vec![],
                EngineOptions { no_llm: true },
            )
            .unwrap(),
        );
        (router(engine.clone()), engine)
    }

    async fn body(r: Response) -> String {
        String::from_utf8(
            axum::body::to_bytes(r.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn search_escapes_html_and_neutralises_bad_links() {
        let (app, _) = app();
        let r = app
            .oneshot(Request::get("/?q=rust").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let html = body(r).await;
        assert!(
            html.contains("Rust &lt;Engineer&gt;"),
            "title must be escaped"
        );
        assert!(
            !html.contains("javascript:alert"),
            "non-http links must not be rendered"
        );
        assert!(!html.contains("Designer"), "filtered by query");
    }

    #[tokio::test]
    async fn track_then_board_and_safe_redirect() {
        let (app, engine) = app();
        let id = Job::make_id("lever:acme", "2");
        let form = format!("id={id}&status=applied&note=sent+cv&back=https%3A%2F%2Fevil.example");
        let r = app
            .clone()
            .oneshot(
                Request::post("/track")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from(form))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r.headers()["location"],
            "/",
            "external redirect targets are ignored"
        );
        assert_eq!(engine.store.applications(None).unwrap()[0].notes, "sent cv");

        let html = body(
            app.oneshot(Request::get("/board").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert!(html.contains("Designer") && html.contains("sent cv"));
    }

    #[tokio::test]
    async fn api_returns_json() {
        let (app, _) = app();
        let r = app
            .oneshot(
                Request::get("/api/jobs?q=designer")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&body(r).await).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
    }
}
