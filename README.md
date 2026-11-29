# rss-reader

A single-user, self-hosted Feed aggregator. It follows RSS, Atom, and JSON Feeds (and, soon, standard.site Publications on the AT Protocol) and serves their Articles three ways:

- a web reader,
- an OPDS catalog for e-readers (built for CrossPoint on the Xteink X4; KOReader works too),
- an MCP server so AI agents can browse, search, and read what you follow.

Design notes: `GLOSSARY.md` (domain terms), `docs/adr/` (decisions), and the spec in issue #1.

> Status: early development. Progress is tracked in issue #1 and its sub-issues.

## Run it

### Docker

```sh
docker build -t rss-reader .
docker run -d --name rss-reader -p 8080:8080 -v rss-reader-data:/data rss-reader
```

The container listens on `0.0.0.0:8080` and keeps everything in `/data`.

### Binary

```sh
cargo build --release
./target/release/rss-reader config.toml   # config file is optional
```

See [`config.example.toml`](config.example.toml) for every setting. Each one can also be set with an `RSS_READER_<SETTING>` environment variable, which overrides the file. For example, `RSS_READER_BIND=0.0.0.0:8080`.

## First run

Open the web UI. Until a password is set, every page leads to the setup form. That one password protects the web UI and, later, the OPDS catalog. MCP agents get their own revocable tokens.

## TLS and exposure

The service speaks plain HTTP and has no built-in TLS. Put it behind something that does:

- **Tailscale**: reach it over your tailnet, or use `tailscale serve` to add HTTPS.
- **Reverse proxy** (Caddy, nginx, Traefik): terminate TLS and proxy to port 8080, then set `secure_cookies = true`.

Login has no rate limiting yet, so prefer a private network over exposing it to the internet.

## Backups

All state is in the data directory: the SQLite database (`rss-reader.db`, plus its `-wal`/`-shm` files while running) and caches. Back up the directory, ideally while the service is stopped or with `sqlite3 rss-reader.db ".backup backup.db"`.

## E-reader (OPDS) setup

_Coming with the OPDS work (#9 onward)._ On CrossPoint: **Settings → Connectivity → OPDS Servers → Add Server**. Enter the catalog URL (`https://<your-host>/opds`) and your password. The username can be anything, because the catalog uses HTTP Basic auth.

## Agents (MCP) setup

_Coming with the MCP work (#19, #20)._ Create a token in the web UI, then point your MCP client at `https://<your-host>/mcp` with `Authorization: Bearer <token>`.

## Development

See [`AGENTS.md`](AGENTS.md). In short: `cargo test` runs the full suite through the app's HTTP interface, and `cargo clippy --all-targets` should stay clean.
