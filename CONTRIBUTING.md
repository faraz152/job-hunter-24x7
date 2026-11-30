# Contributing

Thanks for helping! The most valuable contributions right now are **new connectors** and
**better extraction**. See [ROADMAP.md](ROADMAP.md) for what's planned.

## Setup

Rust 1.89+ is required.

```bash
cargo test --workspace
```

```bash
cargo clippy --workspace --all-targets
```

```bash
cargo fmt --all
```

Tests never touch the network. Connector tests use `wiremock` with small synthetic responses
in the real API shape. Please don't commit real API responses: they contain third-party content.

## Ground rules

- **Official APIs only.** No scraping of sites whose terms forbid it, no CAPTCHA or bot-detection
  workarounds, no logged-in session reuse. Respect attribution requirements in `SourceInfo::notes`.
- **Keys never in files.** Config holds env var names; keys are read from the environment.
- **Be polite.** Send the shared User-Agent and keep request volume low (most sources update
  hourly or daily).
- **Degrade gracefully.** A source failing, or no LLM configured, should never break a run.

## Adding a connector

See "Adding a source" in [ARCHITECTURE.md](ARCHITECTURE.md). A good PR includes the connector,
a mock test, a config entry in `jobhunt.example.toml`, and a row in the README sources table.

## Commit style

Small focused commits with an imperative subject ("Add Workable connector"). Run fmt, clippy and
the tests before pushing.
