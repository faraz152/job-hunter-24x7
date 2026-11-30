# Roadmap

## Status: Milestone 1 done (v0.1, 2026-11-30)

Verified with a live run on 2026-11-30, using no API keys:

| Source | Fetched | Became jobs |
|---|---|---|
| Hacker News | 235 comments | 212 jobs |
| Arbeitnow | 600 jobs | 600 jobs |
| Mastodon | 127 posts | 31 jobs |
| Bluesky | 99 posts | 10 jobs |

Remote OK could not be reached from the test environment's network; its parser is covered by a mock test.

### Milestone 1 — Foundation ✅
- [x] Workspace: core / llm / connectors / extract / store / engine / cli / web
- [x] Connectors: HN, Greenhouse, Lever, Ashby, Remote OK, Arbeitnow, Adzuna, Mastodon, Bluesky, Reddit
- [x] Heuristic extraction (HN pipe format, `#hiring` posts, salary parsing, job-seeker filtering)
- [x] LLM layer: Anthropic + OpenAI-compatible (OpenAI, Gemini, Ollama, OpenRouter, Groq, DeepSeek, Mistral, xAI, Together), fallback chains, cache
- [x] SQLite + FTS5 search, cross-source dedupe, seen-post log
- [x] Application tracker (CLI + web)
- [x] Résumé ↔ job matching (`jobhunt match`)
- [x] Server-rendered web UI (search, job detail, board, fetch button, JSON API)

## Milestone 2 — Better data (next)
- [ ] **Company discovery for ATS boards.** Import curated Greenhouse/Lever/Ashby slug lists
      (prior art: `kalil0321/ats-scrapers`, MIT) so users don't have to find slugs by hand.
- [ ] **Re-extract with LLM.** `jobhunt reextract --since 7` upgrades heuristic jobs once a key is added.
- [ ] **Scam / spam scoring.** Flag posts with crypto-payment asks, Telegram-only contact, and so on.
- [ ] **Skills normalization.** Map tags to a canonical skill list for filtering.
- [ ] **Salary normalization.** Convert currency and period for "≥ $X/yr" filters.
- [ ] **Bluesky auth fallback.** Use an app password via `com.atproto.server.createSession`.
- [ ] **Telegram channels** (bot token).
- [ ] **More ATS:** Workable, SmartRecruiters, Recruitee, Personio public feeds.
- [ ] **Polite scheduling.** Per-source minimum refresh interval, `ETag`/`If-Modified-Since` caching.

## Milestone 3 — Job hunting
- [ ] Saved searches and alerts (new matches by email, ntfy or a webhook)
- [ ] `jobhunt serve --schedule 6h` background fetching
- [ ] Cover-letter / résumé tailoring drafts (user-triggered, LLM)
- [ ] Kanban drag-and-drop board and keyboard shortcuts (needs hydration, below)
- [ ] Export applications to CSV
- [ ] Hiring-trends page: skills, companies and salaries over the last 30 days

## Milestone 4 — Web UI hydration and packaging
- [ ] Leptos hydration (islands) for interactive filters and the board. This needs `cargo-leptos`,
      which currently requires Rust ≥ 1.97 (`rustup update`). The existing SSR components are reused.
- [ ] Docker image and `docker compose` with a volume for the DB
- [ ] Prebuilt binaries via GitHub Releases (cargo-dist)
- [ ] Optional auth (single password or reverse-proxy header) for non-localhost deployments

## Launch checklist (open source)
- [x] Set the repository URL (github.com/faraz152/job-hunter-24x7) in `Cargo.toml`, the README and the default User-Agent
- [x] CI: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test` on Linux/macOS/Windows, MSRV 1.89 check
- [ ] Demo GIF of `fetch` → `search` → web UI
- [ ] Seed good-first-issues: one per new connector in Milestone 2
- [ ] Show HN post timed with the first-of-month "Who is hiring?" thread

## Known limitations
- Bluesky search relies on unauthenticated access to `api.bsky.app`. It is undocumented and may change.
- Reddit needs each user to register and get approval for their own API app.
- Heuristic extraction misses some multi-role and unconventional posts. An LLM profile fixes most of these.
- The web UI has no auth. Keep it on localhost or put it behind an authenticating proxy.
