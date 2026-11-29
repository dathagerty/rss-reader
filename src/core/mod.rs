//! The core owns the domain and all persistence. HTTP surfaces call it and
//! never touch SQL themselves.

pub mod auth;

use std::path::Path;
use std::sync::Arc;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

use crate::clock::Clock;

#[derive(Clone)]
pub struct Core {
    db: SqlitePool,
    clock: Arc<dyn Clock>,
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
        Ok(Core { db, clock })
    }
}
