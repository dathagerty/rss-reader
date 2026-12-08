# AGENTS.md

## Agent skills

### Issue tracker

Issues live in GitHub Issues on `dathagerty/rss-reader`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role vocabulary (needs-triage, needs-info, ready-for-agent, ready-for-human, wontfix). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: root `GLOSSARY.md` + `docs/adr/`. See `docs/agents/domain.md`.

## Development

- `cargo test` runs everything. Tests drive the whole app over HTTP via the harness in `tests/common/` (temp SQLite, mock upstream server, `FakeClock`, `App::run_due_work`). Don't add tests below that seam without agreement (see #1 "Testing Decisions").
- `cargo clippy --all-targets` and `cargo fmt` should be clean.
- Run locally: `cargo run -- path/to/config.toml` (all settings also via `RSS_READER_*` env vars).
- A new setting in `src/config.rs` must also be added to `config.example.toml` and the README's configuration table.
- HTTP surfaces (web, OPDS, MCP) call `Core`; only `src/core/` touches SQL.
