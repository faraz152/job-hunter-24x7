# Architecture

jobhunt is a Cargo workspace of small crates with one-way dependencies. The core
crate knows nothing about any platform, provider or database, so each of those
can be swapped or extended on its own.

```mermaid
flowchart LR
    subgraph Sources["connectors (one per platform)"]
        HN[Hacker News]
        ATS[Greenhouse / Lever / Ashby]
        JB[Remote OK / Arbeitnow / Adzuna]
        SOC[Mastodon / Bluesky / Reddit]
    end
    Sources -- "Fetched::Job (structured)" --> ENG
    Sources -- "Fetched::Post (free text)" --> EX
    EX["extract<br/>heuristic | LLM"] -- "Job[]" --> ENG
    LLM["llm<br/>Anthropic · OpenAI-compatible"] --> EX
    LLM --> MATCH[résumé matching]
    ENG["engine<br/>run · dedupe · report"] --> ST[("store<br/>SQLite + FTS5")]
    ST --> CLI[cli]
    ST --> WEB[web<br/>Leptos SSR + axum]
    MATCH --> CLI
```

## Crates

| Crate | Responsibility | Depends on |
|---|---|---|
| `jobhunt-core` | `Job`, `RawPost`, `Query`, the `Connector` trait, text helpers, fingerprints | — |
| `jobhunt-llm` | `LlmProvider` trait; Anthropic client; OpenAI-compatible client with provider presets; profile config; fallback chains; JSON validation + retry | — |
| `jobhunt-connectors` | One module per source, official APIs only | core |
| `jobhunt-extract` | `RawPost` → `Job[]`: rule-based extractor, LLM extractor (cached, falls back to rules) | core, llm |
| `jobhunt-store` | SQLite schema, FTS5 search, dedupe, seen-post log, LLM cache, application tracker | core |
| `jobhunt-engine` | `jobhunt.toml`, building connectors/extractor from config, the run pipeline, résumé matching | all of the above |
| `jobhunt-cli` | `jobhunt` binary | engine, store |
| `jobhunt-web` | `jobhunt-web` binary: server-rendered Leptos pages, HTML forms, `/api/jobs` JSON | engine, store |

## The pipeline (`Engine::run`)

1. **Fetch.** All enabled connectors run concurrently, each with a 120 s timeout. A failing
   source is reported and doesn't affect the others.
2. **Split.** Structured sources return `Fetched::Job`. Social sources return `Fetched::Post`.
3. **Skip seen posts.** Post ids recorded in `seen_posts` are skipped, so re-runs only
   extract new posts (and never pay for an LLM call twice).
4. **Extract.** Posts go through the extractor with bounded concurrency
   (`defaults.extract_concurrency`). The LLM extractor caches by
   `hash(task, model, text)` and falls back to rules on any error.
5. **Store.** Jobs are upserted by `id = hash(source, external_id)`; the report counts new ones.
6. **Dedupe at read time.** Every job has a `fingerprint = hash(normalized company + title)`.
   Search collapses rows that share one, and `duplicates_of` lists the other copies
   ("Also posted on").

## Key decisions

- **Official APIs only.** Sources whose terms forbid automated access (LinkedIn, Indeed, …)
  are out of scope. This keeps users' accounts and the project safe.
- **Bring your own keys, never stored.** The config holds env var *names*. Keys live in the environment.
- **LLM optional.** Every feature except `match` works without an LLM; heuristics handle HN's
  `Company | Role | Location` convention and obvious `#hiring` posts.
- **Structured output per provider.** Anthropic uses `output_config.format` (JSON schema).
  Forced `tool_choice` is avoided because current Claude models reject it. OpenAI-compatible
  providers use `response_format: json_schema`, `json_object`, or a prompt-only mode, depending
  on the preset. Every result is validated with serde and retried once with the error.
- **SQLite + FTS5.** Single file, no server, fast full-text search with BM25 ranking
  (title weighted highest). External-content FTS kept in sync by triggers.
- **Server-rendered web UI.** Leptos components rendered on the server with plain HTML forms:
  no JS or wasm, works on slow connections. Hydration can be added later with the same
  components (see ROADMAP).
- **Safe by default.** The web server binds to localhost and has no auth. External URLs render as
  links only if they're http(s), and redirects only go to same-site paths.

## Adding a source

1. Create `crates/connectors/src/<name>.rs` with a `Config` struct (`Deserialize`,
   `#[serde(default, deny_unknown_fields)]`) and a type implementing `Connector`:
   - `info()` gives the id, kind (`JobBoard` or `Social`), whether a key is needed, and any
     attribution or terms notes.
   - `fetch()` uses `ctx.http` and the `get_json` helper, respects `query.since()` and
     `query.limit`, and returns `Fetched::Job` for structured data or `Fetched::Post` for free text.
2. Add a `wiremock` test that runs against a synthetic response in the real shape.
3. Register it in `SourcesConfig` (`crates/engine/src/config.rs`) and `build_connectors`
   (`crates/engine/src/lib.rs`), and document it in `jobhunt.example.toml` and the README table.

## Adding an LLM provider

If it speaks the OpenAI Chat Completions protocol, add a `ProviderKind` variant and a preset
(base URL, key env var, JSON mode) in `crates/llm/src/config.rs`. Otherwise implement
`LlmProvider` in a new module, as `anthropic.rs` does.
