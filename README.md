# rss-reader

A single-user, self-hosted Feed aggregator. It follows RSS, Atom, and JSON Feeds and [standard.site](https://standard.site) Publications on the AT Protocol, and serves their Articles three ways:

- **a web reader**: Folders, Starred, full-text search, keyboard shortcuts, OPML import/export;
- **an OPDS catalog** for e-readers, built for CrossPoint on the Xteink X4 (KOReader works too): Articles and Digests as EPUBs with images shrunk for a small grayscale screen;
- **an MCP server** so AI agents can browse, search, and read what you follow.

Design notes: `GLOSSARY.md` (domain terms), `docs/adr/` (decisions), and the spec in issue #1.

## Run it

### Docker

```sh
docker build -t rss-reader .
docker run -d --name rss-reader -p 8080:8080 -v rss-reader-data:/data rss-reader
```

The container listens on `0.0.0.0:8080` and keeps everything in `/data`. Pass settings as `-e RSS_READER_<SETTING>=…` (see below).

### Binary

```sh
cargo build --release
./target/release/rss-reader config.toml   # the config file is optional
```

## Configuration

Every setting is optional. [`config.example.toml`](config.example.toml) lists them all with their defaults and what they do. Any setting can also come from an environment variable named `RSS_READER_<SETTING>` (for example `RSS_READER_BIND=0.0.0.0:8080` or `RSS_READER_RETENTION_DAYS=30`), which overrides the file.

| Setting | Default | What it does |
|---|---|---|
| `bind` | `127.0.0.1:8080` | Address to listen on |
| `data_dir` | `data` | Database and caches; back this up |
| `secure_cookies` | `false` | Secure login cookie; set when served over HTTPS |
| `trust_forwarded_for` | `false` | Throttle logins per `X-Forwarded-For` client; set behind a reverse proxy |
| `default_poll_interval_minutes` | `30` | How often Feeds are checked |
| `fetch_concurrency` | `4` | Feeds fetched at once |
| `fetch_timeout_seconds` | `30` | Outbound request timeout |
| `user_agent` | `rss-reader/<version>` | User-Agent on outbound requests |
| `plc_directory_url` | `https://plc.directory` | `did:plc` lookups |
| `handle_resolver_url` | `https://public.api.bsky.app` | Turns `@handles` into DIDs |
| `retention_days` | `90` | Days before Read, non-Starred Articles are deleted |
| `unread_cap_per_feed` | `1000` | Unread Articles kept per Feed |
| `epub_image_budget_bytes` | `1500000` | Image bytes per Article EPUB (Digests: 3×) |
| `digest_size` | `50` | Articles per Digest |

## First run

Open the web UI. Until a password is set, every page leads to the setup form. That one password protects the web UI and the OPDS catalog; agents get their own tokens.

## Following Feeds

Paste any of these into the box on the home page:

- a feed URL (RSS, Atom, JSON Feed);
- a website (`https://blog.example.com` or just `blog.example.com`): its advertised feeds are found, and if it offers several (including a standard.site Publication) you choose; RSS is preselected;
- an `@handle` or an `at://…/site.standard.publication/…` URI for a standard.site Publication.

Or import an OPML file under **Import/export**. Each Feed's settings page sets its name, Folder, polling interval, whether to fetch full text from Article pages, and whether its EPUBs include images.

Keyboard shortcuts: `j`/`k` next/previous Article, `o` or Enter to open, `s` Star, `m` toggle Read.

## TLS and exposure

The service speaks plain HTTP and has no built-in TLS. Put it behind something that does, and prefer a private network:

- **Tailscale**: reach it over your tailnet, or `tailscale serve` for HTTPS.
- **Reverse proxy** (Caddy, nginx, Traefik): terminate TLS and proxy to port 8080, then set `secure_cookies = true` and `trust_forwarded_for = true`.

Wrong passwords are throttled per client: after 5 failures in 15 minutes (web and e-reader combined) that client must wait, even with the right password. Without `trust_forwarded_for` behind a proxy, all clients look alike, so set it there. The log warns you if it sees forwarded headers it is ignoring.

## E-reader (OPDS) setup

The catalog lives at `/opds` and uses HTTP Basic auth: any username, your password.

On **CrossPoint** (Xteink X4): **Settings → Connectivity → OPDS Servers → Add Server**, then enter
- **OPDS Server URL**: `https://<your-host>/opds`
- **Username**: anything (e.g. `reader`)
- **Password**: your rss-reader password

Then open **OPDS Browser**. On **KOReader**: *Search → OPDS catalog → +* with the same URL and credentials.

What you'll find:
- **Unread**, **Starred**, **Folders → Feeds**: each Article downloads as an EPUB (images shrunk to 480 px grayscale). Search works from the device too.
- **Digests**: "New Digest: …" for all unread, Starred, a Folder, or a Feed bundles the newest 50 Articles into one EPUB, a section per Feed. **Previous Digests** lets you download one again or mark all of its Articles Read.
- **Mark read**: Articles you downloaded; opening one marks it Read, so you can tidy up from the device.

Downloading never marks anything Read.

## Agents (MCP) setup

1. Open **Agents** in the web UI, name the agent, and create a token. Copy it; it is shown once.
2. Point your MCP client at `https://<your-host>/mcp` (Streamable HTTP) with the header `Authorization: Bearer <token>`.

For example, in a client that takes a JSON server list:

```json
{
  "mcpServers": {
    "rss-reader": {
      "type": "http",
      "url": "https://reader.example.com/mcp",
      "headers": { "Authorization": "Bearer rr_…" }
    }
  }
}
```

Tools: `list_feeds`, `list_articles`, `search_articles`, `get_article` (Markdown body on request, in pieces), `set_read`, `set_starred`, `add_feed`. Reading never marks anything Read, and agents cannot delete anything or change Folders or Feed settings. Revoke a token on the Agents page at any time.

## Backups

All state is in the data directory: the SQLite database (`rss-reader.db`, plus `-wal`/`-shm` files while running) and caches that can be rebuilt. Back up the directory while the service is stopped, or use `sqlite3 rss-reader.db ".backup backup.db"`.

## Development

See [`AGENTS.md`](AGENTS.md). In short: `cargo test` runs the full suite through the app's HTTP interfaces, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` must pass, and CI runs all three plus a Docker build on every pull request.
