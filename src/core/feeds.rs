//! Following Feeds and refreshing their Articles.

use chrono::{DateTime, Utc};

use super::{Core, Id};
use crate::fetch::FetchError;
use crate::parse::{self, ParsedFeed};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Feed {
    pub id: Id,
    pub url: String,
    pub title: String,
    pub site_url: Option<String>,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedSummary {
    pub id: Id,
    pub title: String,
    pub unread: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum SubscribeError {
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("{url} is not an RSS, Atom, or JSON feed")]
    NotAFeed { url: String },
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<sqlx::Error> for SubscribeError {
    fn from(e: sqlx::Error) -> Self {
        SubscribeError::Other(e.into())
    }
}

impl Core {
    /// Follow the feed at `url` (or refresh it if already followed) and store
    /// its Articles.
    pub async fn subscribe(&self, url: &str) -> Result<Id, SubscribeError> {
        let fetched = self.fetcher.get(url).await?;
        let parsed = parse::syndication(&fetched.body, &fetched.url).map_err(|_| {
            SubscribeError::NotAFeed {
                url: url.to_owned(),
            }
        })?;
        Ok(self.store_fetch(url, parsed).await?)
    }

    pub async fn feeds(&self) -> anyhow::Result<Vec<FeedSummary>> {
        Ok(sqlx::query_as(
            "SELECT f.id, f.title,
                    COALESCE(SUM(a.read_at IS NULL AND a.id IS NOT NULL), 0) AS unread
             FROM feeds f LEFT JOIN articles a ON a.feed_id = f.id
             GROUP BY f.id
             ORDER BY f.title COLLATE NOCASE",
        )
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn feed(&self, id: Id) -> anyhow::Result<Option<Feed>> {
        Ok(
            sqlx::query_as("SELECT id, url, title, site_url, icon_url FROM feeds WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.db)
                .await?,
        )
    }

    async fn store_fetch(&self, url: &str, parsed: ParsedFeed) -> Result<Id, sqlx::Error> {
        let now = self.clock.now();
        let title = parsed.title.unwrap_or_else(|| fallback_title(url));
        let mut tx = self.db.begin().await?;
        let (feed_id,): (Id,) = sqlx::query_as(
            "INSERT INTO feeds (url, title, site_url, icon_url, created_at, last_fetched_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (url) DO UPDATE SET
                title = excluded.title, site_url = excluded.site_url,
                icon_url = excluded.icon_url, last_fetched_at = excluded.last_fetched_at
             RETURNING id",
        )
        .bind(url)
        .bind(&title)
        .bind(&parsed.site_url)
        .bind(&parsed.icon_url)
        .bind(now)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        for article in parsed.articles {
            let sort_at: DateTime<Utc> = article.published_at.unwrap_or(now);
            sqlx::query(
                "INSERT INTO articles (feed_id, identity_key, link, title, author, published_at,
                                       updated_at, feed_content, first_seen_at, sort_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT (feed_id, identity_key) DO UPDATE SET
                    link = excluded.link, title = excluded.title, author = excluded.author,
                    published_at = excluded.published_at, updated_at = excluded.updated_at,
                    feed_content = excluded.feed_content,
                    sort_at = COALESCE(excluded.published_at, articles.sort_at)",
            )
            .bind(feed_id)
            .bind(&article.identity_key)
            .bind(&article.link)
            .bind(&article.title)
            .bind(&article.author)
            .bind(article.published_at)
            .bind(article.updated_at)
            .bind(&article.content)
            .bind(now)
            .bind(sort_at)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(feed_id)
    }
}

fn fallback_title(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}
