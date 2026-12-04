//! The core owns the domain and all persistence. HTTP surfaces call it and
//! never touch SQL themselves.

mod articles;
pub mod auth;
mod feeds;

pub use articles::{Article, ArticleList, ArticleSummary, Page};
pub use feeds::{Feed, FeedSummary, SubscribeError};

use std::path::Path;
use std::sync::Arc;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

use crate::clock::Clock;
use crate::fetch::Fetcher;

#[derive(Clone)]
pub struct Core {
    db: SqlitePool,
    clock: Arc<dyn Clock>,
    fetcher: Fetcher,
}

impl Core {
    pub async fn open(data_dir: &Path, clock: Arc<dyn Clock>) -> anyhow::Result<Core> {
        std::fs::create_dir_all(data_dir)?;
        let options = SqliteConnectOptions::new()
            .filename(data_dir.join("rss-reader.db"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true);
        let db = SqlitePool::connect_with(options).await?;
        sqlx::migrate!().run(&db).await?;
        Ok(Core {
            db,
            clock,
            fetcher: Fetcher::new(),
        })
    }
}

/// Database row id of a Feed or Article.
pub type Id = i64;
