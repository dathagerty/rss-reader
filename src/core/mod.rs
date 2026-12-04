//! The core owns the domain and all persistence. HTTP surfaces call it and
//! never touch SQL themselves.

mod agents;
mod articles;
pub mod auth;
mod digests;
mod downloads;
mod epubs;
mod extraction;
mod feeds;
mod folders;
mod navigation;
mod opml;
mod publications;
mod retention;
mod search;
mod throttle;

pub use crate::discover::{Candidate, FeedFormat};
pub use agents::{AgentArticle, AgentFeed, AgentToken, ArticleQuery};
pub use articles::{Article, ArticleList, ArticleSummary, Page, Scope};
pub use digests::{DigestScope, DigestSummary};
pub use epubs::EpubFile;
pub use feeds::{AddFeed, Feed, FeedSettings, FeedSummary, SubscribeError};
pub use folders::{FeedTree, Folder, FolderError, FolderGroup};
pub use navigation::ListContext;
pub use opml::{ImportError, ImportReport};
pub use search::{SearchHit, SearchResults};

use std::sync::Arc;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

use crate::clock::Clock;
use crate::config::Config;
use crate::fetch::Fetcher;
use crate::standard_site::AtClient;

#[derive(Clone)]
pub struct Core {
    db: SqlitePool,
    clock: Arc<dyn Clock>,
    fetcher: Fetcher,
    atproto: AtClient,
    settings: Arc<Settings>,
    verified_password: Arc<std::sync::Mutex<Option<VerifiedPassword>>>,
    last_retention: Arc<std::sync::Mutex<Option<chrono::DateTime<chrono::Utc>>>>,
    throttle: Arc<throttle::Throttle>,
}

/// Fingerprint of a recently verified password and when that expires.
type VerifiedPassword = ([u8; 32], chrono::DateTime<chrono::Utc>);

/// The parts of [`Config`] the core needs.
struct Settings {
    default_poll_interval_minutes: u32,
    fetch_concurrency: usize,
    epub_image_budget_bytes: usize,
    epub_cache_dir: std::path::PathBuf,
    retention_days: u32,
    unread_cap_per_feed: u32,
    digest_size: u32,
}

impl Core {
    pub async fn open(config: &Config, clock: Arc<dyn Clock>) -> anyhow::Result<Core> {
        let data_dir = &config.data_dir;
        std::fs::create_dir_all(data_dir)?;
        let options = SqliteConnectOptions::new()
            .filename(data_dir.join("rss-reader.db"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true);
        let db = SqlitePool::connect_with(options).await?;
        sqlx::migrate!().run(&db).await?;
        let fetcher = Fetcher::new(
            std::time::Duration::from_secs(config.fetch_timeout_seconds.max(1)),
            &config.user_agent,
        );
        let core = Core {
            db,
            clock,
            fetcher: fetcher.clone(),
            atproto: AtClient::new(
                fetcher,
                &config.plc_directory_url,
                &config.handle_resolver_url,
            ),
            settings: Arc::new(Settings {
                default_poll_interval_minutes: config.default_poll_interval_minutes.max(1),
                fetch_concurrency: config.fetch_concurrency.max(1),
                epub_image_budget_bytes: config.epub_image_budget_bytes,
                epub_cache_dir: data_dir.join("epub-cache"),
                retention_days: config.retention_days,
                unread_cap_per_feed: config.unread_cap_per_feed,
                digest_size: config.digest_size.max(1),
            }),
            verified_password: Arc::default(),
            last_retention: Arc::default(),
            throttle: Arc::default(),
        };
        core.index_missing_articles().await?;
        Ok(core)
    }
}

impl Core {
    /// The current time according to the injected clock.
    pub fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock.now()
    }
}

/// Database row id of a Feed or Article.
pub type Id = i64;
