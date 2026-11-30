# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Commands

```bash
cargo test --workspace                          # all tests (no network; ~40 tests)
cargo test -p jobhunt-store                     # one crate
cargo test -p jobhunt-connectors hn::           # one module's tests
cargo test -p jobhunt-engine --test pipeline    # the end-to-end pipeline test
cargo clippy --workspace --all-targets          # must stay warning-free (CI uses -D warnings)
cargo fmt --all
cargo run -p jobhunt-cli -- fetch               # live run against keyless sources
cargo run -p jobhunt-cli -- search rust --remote
cargo run --release -p jobhunt-web              # UI on http://127.0.0.1:3000
```

The CLI binary is `jobhunt` and the web binary is `jobhunt-web`. Both read `jobhunt.toml` from the cwd (override with `-c` or `JOBHUNT_CONFIG`). The database defaults to `data/jobhunt.db` relative to the cwd. Set `JOBHUNT_LOG=debug` for tracing output. Use `--no-llm` to force heuristic extraction and `--json` for machine-readable output.

## Architecture

The workspace is a one-way dependency chain:

```
core → llm, connectors, store → extract (core+llm) → engine → cli, web
```

`jobhunt-core` has no knowledge of any platform, provider or DB.

- **Data flow (`Engine::run`, crates/engine/src/lib.rs)**:
  1. All connectors fetch concurrently, each with a 120s timeout. A failure goes into that source's `SourceReport` and never aborts the run.
  2. Connectors return `Fetched::Job`, for structured ATS and job-board data, or `Fetched::Post`, for free text from HN, Mastodon, Bluesky and Reddit.
  3. Posts whose id is in the `seen_posts` table are skipped.
  4. The remaining posts go through an `Extractor` with bounded concurrency. The LLM extractor caches results in `llm_cache` and falls back to `HeuristicExtractor` on any error.
  5. The resulting jobs are upserted.
- **Identity vs. dedupe**:
  - `Job.id = hash(source, external_id)` is the upsert key.
  - `Job.fingerprint = hash(normalize(company) + normalize(title))` is the cross-source duplicate key.
  - Dedupe happens at **read time**: `Store::search` over-fetches and collapses rows that share a fingerprint, and `duplicates_of` lists the other copies. Always call `Job::finalize()` after setting fields, because it recomputes id, fingerprint and the remote guess.
- **Source strings**: `"hn"` or `"<connector>:<board>"` (e.g. `greenhouse:stripe`, `reddit:forhire`). Search's source filter matches the prefix before `:`.
- **Apply links** are stored as a tag `apply:<url>`. The CLI and UI treat tags containing `:` as metadata, not skills.
- **Adding a connector** touches three places:
  - Its module in `crates/connectors`.
  - The `SourcesConfig` field in `crates/engine/src/config.rs`.
  - `build_connectors` in `crates/engine/src/lib.rs`.

  Keyless sources are enabled by default in `SourcesConfig::default()`. Board-based ones (greenhouse, lever, ashby) only run when their list is non-empty. All config structs use `#[serde(default, deny_unknown_fields)]`, so typos in `jobhunt.toml` are errors.
- **`jobhunt.example.toml` is compiled in** (`include_str!` → `jobhunt init`). The `example_config_parses` test fails if it drifts from the config structs, so update it alongside any config change.
- **LLM layer (crates/llm)**:
  - `LlmProvider::complete_json` + `extract::<T>()` gives serde validation with one retry that feeds the error back to the model.
  - Profiles in `[llm.profiles.*]` are built by `LlmConfig::build`, which wraps fallbacks in a `FallbackChain`. The chain only falls through on retryable errors: HTTP errors, 429, 5xx.
  - Every OpenAI-compatible provider is a preset (base URL, key env var, `JsonMode`, max-tokens field name) in `config.rs`.
  - API keys are only ever read from env vars named in config.
- **Web UI (crates/web)**:
  - Leptos components rendered server-side to strings (`ui.rs::document`), plus axum handlers and plain HTML forms. There is no hydration, wasm or JS.
  - External URLs must go through `safe_href` (http/https only), and form redirects through `safe_back`; tests cover both.
  - `/api/jobs` exposes the same search as JSON.
  - The server binds to localhost by default because it has no auth.

## Gotchas

- **Anthropic structured output** uses `output_config.format` (`json_schema`), not forced `tool_choice`. Current Claude models (Opus 5.5, Sonnet 5.5, Fable 5.1/5.2) reject forced tool choice with a 400.
  - Schemas must have `additionalProperties: false` on every object and no min/max/length keywords. `anthropic::conform_schema` enforces this automatically.
  - Check `stop_reason` for `refusal` or `max_tokens` before parsing.
  - Thinking is always on, so keep `max_tokens` generous.
- **`serde_json::json!` treats a bare `null` as a JSON null literal even if a variable named `null` is in scope.** Don't name variables `null`, `true` or `false` inside `json!`.
- **MSRV-aware resolver (resolver 3)**: `rust-version` in the root `Cargo.toml` (1.89) controls which dependency versions resolve. Setting it lower silently pins old crates; that once resolved Leptos to 0.8.3, which fails to compile.
- **cargo-leptos isn't used**, because its latest release needs Rust ≥ 1.97. The web crate is a normal workspace member built with plain `cargo`. Hydration is a ROADMAP item.
- **Connector tests** use `wiremock` with small synthetic responses in the real API shape. Don't commit real API payloads: they contain third-party content.
- **Live API quirks** (verified 2026-11-30):
  - Bluesky unauthenticated search only works on `api.bsky.app` and returns 400 if you pass `since`, so the date is filtered locally.
  - Reddit's unauthenticated `.json` is blocked; it needs OAuth.
  - Remote OK's response element `[0]` is a legal notice.
  - Greenhouse `content` is entity-escaped HTML; `html_to_text` handles it.
- **Scope rule**: official/public APIs only. LinkedIn, Indeed and similar sites are deliberately unsupported; don't add scrapers for sites whose terms forbid it. Attribution requirements live in each connector's `SourceInfo::notes`.

See README.md (usage, sources, providers), ARCHITECTURE.md (design decisions, extension guides) and ROADMAP.md (milestones, known limitations).
