use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

/// Runtime configuration, from an optional TOML file overlaid with
/// `RSS_READER_*` environment variables.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Address the HTTP server listens on.
    pub bind: SocketAddr,
    /// Directory holding the database and caches.
    pub data_dir: PathBuf,
    /// Mark the session cookie `Secure`. Enable when served over HTTPS
    /// (e.g. behind a TLS-terminating reverse proxy).
    pub secure_cookies: bool,
    /// Minutes between polls of a Feed that has no interval of its own.
    pub default_poll_interval_minutes: u32,
    /// How many Feeds may be fetched at the same time.
    pub fetch_concurrency: usize,
    /// Give up on an outbound request after this many seconds.
    pub fetch_timeout_seconds: u64,
    /// Most bytes of images one Article's EPUB may carry.
    pub epub_image_budget_bytes: usize,
    /// Where `did:plc` identities are resolved.
    pub plc_directory_url: String,
    /// Service answering `com.atproto.identity.resolveHandle`.
    pub handle_resolver_url: String,
    /// Days after being Read that a non-Starred Article is deleted.
    pub retention_days: u32,
    /// Most unread (non-Starred) Articles kept per Feed; oldest go first.
    pub unread_cap_per_feed: u32,
    /// Most Articles in one Digest (the newest in its scope).
    pub digest_size: u32,
    /// Take the client address for login throttling from the last entry of
    /// `X-Forwarded-For`. Enable only behind a reverse proxy that sets it;
    /// otherwise clients could pick their own address.
    pub trust_forwarded_for: bool,
    /// User-Agent sent on every outbound request.
    pub user_agent: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            bind: "127.0.0.1:8080".parse().unwrap(),
            data_dir: PathBuf::from("data"),
            secure_cookies: false,
            default_poll_interval_minutes: 30,
            fetch_concurrency: 4,
            fetch_timeout_seconds: 30,
            epub_image_budget_bytes: 1_500_000,
            plc_directory_url: "https://plc.directory".into(),
            handle_resolver_url: "https://public.api.bsky.app".into(),
            retention_days: 90,
            unread_cap_per_feed: 1000,
            digest_size: 50,
            trust_forwarded_for: false,
            user_agent: concat!("rss-reader/", env!("CARGO_PKG_VERSION")).into(),
        }
    }
}

impl Config {
    pub fn load(file: Option<&Path>) -> anyhow::Result<Config> {
        let mut figment = Figment::from(Serialized::defaults(Config::default()));
        if let Some(file) = file {
            figment = figment.merge(Toml::file_exact(file));
        }
        Ok(figment.merge(Env::prefixed("RSS_READER_")).extract()?)
    }
}
