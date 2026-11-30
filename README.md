# jobhunt

[![CI](https://github.com/faraz152/job-hunter-24x7/actions/workflows/ci.yml/badge.svg)](https://github.com/faraz152/job-hunter-24x7/actions/workflows/ci.yml)

**Self-hosted job search across job boards *and* social platforms — in Rust, with your own API keys.**

Jobs aren't only on job boards. Many of the best ones are a pipe-delimited comment in Hacker News'
monthly *Who is hiring?* thread, a `#hiring` post on Mastodon or Bluesky, or a `[Hiring]` post on
Reddit. jobhunt pulls the last 30 days from all of them, turns free-text posts into structured jobs,
removes cross-posted duplicates, and gives you one fast, private search plus an application tracker.

- **Many sources, official APIs only** — Hacker News, Greenhouse, Lever, Ashby, Remote OK,
  Arbeitnow, Adzuna, Mastodon, Bluesky, Reddit. No scraping of sites that forbid it.
- **Works with zero keys** — keyless sources + built-in rule-based extraction out of the box.
- **Bring any LLM (optional)** — Claude, OpenAI, Gemini, Ollama (local), OpenRouter, Groq,
  DeepSeek, Mistral, xAI, Together, or any OpenAI-compatible server. Used for messy-post
  extraction and résumé ↔ job matching. Results are cached so you never pay twice.
- **Your data stays local** — a single SQLite file with full-text search.
- **Job *hunting*, not just search** — track saved → applied → interviewing → offer, with notes.
- **CLI + web UI** — the web UI is server-rendered Leptos: no JavaScript, fast on slow connections.

## Quick start

```bash
git clone https://github.com/faraz152/job-hunter-24x7 && cd job-hunter-24x7
```

```bash
cargo run --release -p jobhunt-cli -- init      # writes jobhunt.toml
```

```bash
cargo run --release -p jobhunt-cli -- fetch     # pulls the last 30 days
```

```bash
cargo run --release -p jobhunt-cli -- search rust backend --remote
```

```bash
cargo run --release -p jobhunt-web              # http://127.0.0.1:3000
```

Requires Rust 1.89+. After `cargo install --path crates/cli` the commands are just `jobhunt …`.

### CLI

| Command | What it does |
|---|---|
| `jobhunt sources` | List enabled sources and what each needs |
| `jobhunt fetch [-s hn -s greenhouse] [-k rust] [--since 14]` | Fetch, extract, dedupe, store |
| `jobhunt search <words> [--remote] [-s source] [--since N]` | Full-text search (cross-posts collapsed) |
| `jobhunt show <id>` | Full job, apply link, and where else it was posted |
| `jobhunt track <id> saved\|applied\|interviewing\|offer\|rejected\|archived [-n note]` | Track your hunt |
| `jobhunt board` | Your applications by status |
| `jobhunt match --resume cv.md [words]` | LLM-scored fit for each job, with reasons and gaps |
| `jobhunt llm-test <profile>` | Check an LLM profile works |
| `jobhunt stats` | Counts per source |

Add `--json` to any command for scripting, and `--no-llm` to force rule-based extraction.

## Sources

| Source | Key | Notes |
|---|---|---|
| Hacker News *Who is hiring?* | — | Monthly thread via the Algolia HN API |
| Greenhouse / Lever / Ashby | — | List the companies you want in `jobhunt.toml` |
| Remote OK | — | Attribution required (the UI links back) |
| Arbeitnow | — | Mostly EU; non-commercial |
| Mastodon | — | Hashtag timelines across instances you choose |
| Bluesky | — | Uses currently-unauthenticated search; may need auth later |
| Adzuna | free key | Per country; attribution required |
| Reddit | your own app | Reddit requires API approval; non-commercial tier |

**Not supported on purpose:** LinkedIn, Indeed, Glassdoor, Facebook, Instagram. They have no public
job API and their terms forbid scraping; building that in would get users banned and the project taken down.

## LLM providers

All optional. Configure named *profiles* and pick one per task:

```toml
[llm]
extract = "claude"   # turn social posts into jobs
match = "claude"     # résumé matching

[llm.profiles.claude]
provider = "anthropic"
model = "claude-opus-5-5"
effort = "low"
fallback = ["local"]     # used on rate limits / outages

[llm.profiles.local]
provider = "ollama"
model = "your-local-model"
```

Keys come from environment variables (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, …)
and are never written to the config or the database. See [`jobhunt.example.toml`](jobhunt.example.toml)
for every option.

**Privacy:** with an LLM enabled, social-post text is sent to your chosen provider; `match` also sends
your résumé. Use a local Ollama profile if you'd rather nothing leaves your machine.

## Docs

- [ARCHITECTURE.md](ARCHITECTURE.md) — how it fits together, and how to add a source
- [ROADMAP.md](ROADMAP.md) — the plan and milestones
- [CONTRIBUTING.md](CONTRIBUTING.md) — dev setup and conventions

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
