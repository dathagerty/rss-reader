//! Following Feeds and refreshing their Articles.

use chrono::{DateTime, Duration, Utc};
use futures::StreamExt;
use sqlx::{Sqlite, Transaction};

use super::{Core, Id, search};
use crate::discover::{self, Candidate, FeedFormat};
use crate::fetch::{Conditional, FetchError, Fetched, Validators};
use crate::parse::{self, ParsedArticle, ParsedFeed};

/// Consecutive failed polls after which a Feed is flagged as failing.
const FAILING_THRESHOLD: i64 = 3;
/// Longest delay between retries of a failing Feed.
const MAX_BACKOFF: Duration = Duration::hours(24);

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Feed {
    pub id: Id,
    pub url: String,
    /// The owner's name for the Feed if set, else the feed's own title.
    pub title: String,
    pub source_title: String,
    pub title_override: Option<String>,
    pub folder_id: Option<Id>,
    pub poll_interval_minutes: Option<i64>,
    pub extract_content: bool,
    pub epub_images: bool,
    pub site_url: Option<String>,
    pub icon_url: Option<String>,
    pub last_fetched_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i64,
    pub last_error: Option<String>,
    pub unsubscribed: bool,
    pub description: Option<String>,
    /// "RSS", "Atom", "JSON Feed", or "standard.site"; unknown until fetched.
    pub format: Option<String>,
    pub folder_name: Option<String>,
}

impl Feed {
    pub fn is_in(&self, folder: &super::Folder) -> bool {
        self.folder_id == Some(folder.id)
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedSummary {
    pub id: Id,
    pub title: String,
    pub folder_id: Option<Id>,
    pub unread: i64,
    pub failing: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SubscribeError {
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("{url} is not an RSS, Atom, or JSON feed")]
    NotAFeed { url: String },
    #[error("No feeds found at {url}")]
    NoFeedsFound { url: String },
    #[error("standard.site: {0}")]
    Publication(#[from] crate::standard_site::AtError),
    #[error("Found nothing for {input}: as a website, {site}; as a handle, {handle}")]
    Neither {
        input: String,
        site: String,
        handle: String,
    },
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<sqlx::Error> for SubscribeError {
    fn from(e: sqlx::Error) -> Self {
        SubscribeError::Other(e.into())
    }
}

/// Owner-controlled settings of a Feed. `None` means "unset / default".
#[derive(Debug, Clone, Default)]
pub struct FeedSettings {
    pub title_override: Option<String>,
    pub folder_id: Option<Id>,
    pub poll_interval_minutes: Option<i64>,
    pub extract_content: bool,
    pub epub_images: bool,
}

/// Result of adding a Feed from an arbitrary URL.
pub enum AddFeed {
    Subscribed(Id),
    /// The URL is a page advertising several feeds; the owner picks one.
    /// Ordered with the default choice (RSS) first.
    Choose(Vec<Candidate>),
}

impl Core {
    /// Add a Feed from any URL: a feed itself, or a page advertising feeds.
    /// A single advertised feed is subscribed to directly.
    pub async fn add_feed(&self, input: &str) -> Result<AddFeed, SubscribeError> {
        let input = input.trim();
        if input.starts_with("at://") {
            return Ok(AddFeed::Subscribed(self.subscribe(input).await?));
        }
        if let Some(handle) = input.strip_prefix('@') {
            return self.add_by_handle(handle).await;
        }
        if input.contains("://") {
            return self.add_from_url(input).await;
        }
        // No scheme: a website first (over https; never silently
        // downgraded), and only then, for something domain-like, a handle.
        let site = self.add_from_url(&format!("https://{input}")).await;
        let site_error = match site {
            Err(SubscribeError::Other(err)) => return Err(SubscribeError::Other(err)),
            Err(err) => err,
            found => return found,
        };
        if !looks_like_handle(input) {
            return Err(site_error);
        }
        match self.add_by_handle(input).await {
            Err(SubscribeError::Other(err)) => Err(SubscribeError::Other(err)),
            Err(handle_error) => Err(SubscribeError::Neither {
                input: input.to_owned(),
                site: site_error.to_string(),
                handle: handle_error.to_string(),
            }),
            found => found,
        }
    }

    /// The Publications in a handle's AT Protocol repository.
    async fn add_by_handle(&self, handle: &str) -> Result<AddFeed, SubscribeError> {
        let mut publications = self.atproto.publications_of(handle).await?;
        match publications.len() {
            0 => Err(SubscribeError::NoFeedsFound {
                url: format!("@{handle}"),
            }),
            1 => Ok(AddFeed::Subscribed(
                self.subscribe(&publications.remove(0).uri).await?,
            )),
            _ => Ok(AddFeed::Choose(
                publications
                    .into_iter()
                    .map(|p| Candidate {
                        url: p.uri,
                        title: Some(p.name),
                        format: FeedFormat::StandardSite,
                    })
                    .collect(),
            )),
        }
    }

    /// A feed URL, or a page whose advertised feeds are discovered.
    async fn add_from_url(&self, url: &str) -> Result<AddFeed, SubscribeError> {
        if let Some(id) = self.feed_id_by_url(url).await? {
            self.resubscribe(id).await?;
            self.refresh_feed(id).await?;
            return Ok(AddFeed::Subscribed(id));
        }
        let fetched = self.fetcher.get(url).await?;
        if let Ok(parsed) = parse::syndication(&fetched.body, &fetched.url) {
            return Ok(AddFeed::Subscribed(
                self.insert_feed(url, &fetched, parsed).await?,
            ));
        }
        let html = String::from_utf8_lossy(&fetched.body);
        let mut candidates = discover::feed_links(&html, &fetched.url);
        if let Some(publication) = self.advertised_publication(&fetched.url).await {
            candidates.push(publication);
        }
        match candidates.len() {
            0 => Err(SubscribeError::NoFeedsFound {
                url: url.to_owned(),
            }),
            1 => Ok(AddFeed::Subscribed(
                self.subscribe(&candidates.remove(0).url).await?,
            )),
            _ => Ok(AddFeed::Choose(candidates)),
        }
    }

    /// Follow the feed at `url` and store its Articles. Subscribing to a Feed
    /// that is already followed refreshes it.
    pub async fn subscribe(&self, url: &str) -> Result<Id, SubscribeError> {
        if let Some(id) = self.feed_id_by_url(url).await? {
            self.resubscribe(id).await?;
            self.refresh_feed(id).await?;
            return Ok(id);
        }
        if url.starts_with("at://") {
            return self.subscribe_publication(url).await;
        }
        let fetched = self.fetcher.get(url).await?;
        let parsed = parse::syndication(&fetched.body, &fetched.url).map_err(|_| {
            SubscribeError::NotAFeed {
                url: url.to_owned(),
            }
        })?;
        Ok(self.insert_feed(url, &fetched, parsed).await?)
    }

    pub(super) async fn feed_id_by_url(&self, url: &str) -> Result<Option<Id>, sqlx::Error> {
        Ok(
            sqlx::query_as::<_, (Id,)>("SELECT id FROM feeds WHERE url = ?")
                .bind(url)
                .fetch_optional(&self.db)
                .await?
                .map(|(id,)| id),
        )
    }

    async fn insert_feed(
        &self,
        url: &str,
        fetched: &Fetched,
        parsed: ParsedFeed,
    ) -> Result<Id, sqlx::Error> {
        let now = self.clock.now();
        let title = parsed.title.unwrap_or_else(|| fallback_title(url));
        let next_poll = now + self.default_interval();
        let mut tx = self.db.begin().await?;
        let (id,): (Id,) = sqlx::query_as(
            "INSERT INTO feeds (url, title, site_url, icon_url, created_at, last_fetched_at,
                                etag, last_modified, next_poll_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(url)
        .bind(&title)
        .bind(&parsed.site_url)
        .bind(&parsed.icon_url)
        .bind(now)
        .bind(now)
        .bind(&fetched.validators.etag)
        .bind(&fetched.validators.last_modified)
        .bind(next_poll)
        .fetch_one(&mut *tx)
        .await?;
        record_details(&mut tx, id, parsed.description.as_deref(), parsed.format).await?;
        store_articles(&mut tx, id, parsed.articles, now).await?;
        tx.commit().await?;
        if let Err(err) = self.extract_pending(id).await {
            tracing::warn!(feed = id, error = %err, "extraction failed");
        }
        Ok(id)
    }

    /// Fetch a Feed now and record the outcome in its schedule. The error is
    /// also returned so interactive callers can report it.
    pub async fn refresh_feed(&self, id: Id) -> Result<(), SubscribeError> {
        let Some(feed) = self.poll_state(id).await? else {
            return Ok(());
        };
        let outcome = self.fetch_and_store(&feed).await;
        match &outcome {
            Ok(()) => self.record_success(&feed).await?,
            Err(err) => self.record_failure(&feed, &err.to_string()).await?,
        }
        outcome
    }

    /// Refresh every Feed whose next poll is due, a few at a time.
    pub async fn refresh_due_feeds(&self) -> anyhow::Result<()> {
        let due: Vec<(Id,)> = sqlx::query_as(
            "SELECT id FROM feeds
             WHERE unsubscribed_at IS NULL AND (next_poll_at IS NULL OR next_poll_at <= ?)
             ORDER BY next_poll_at",
        )
        .bind(self.clock.now())
        .fetch_all(&self.db)
        .await?;
        let results: Vec<_> = futures::stream::iter(due)
            .map(|(id,)| async move { (id, self.refresh_feed(id).await) })
            .buffer_unordered(self.settings.fetch_concurrency)
            .collect()
            .await;
        for (id, result) in results {
            match result {
                Err(SubscribeError::Other(err)) => return Err(err),
                Err(err) => tracing::info!(feed = id, error = %err, "poll failed"),
                Ok(()) => {}
            }
        }
        Ok(())
    }

    pub async fn feeds(&self) -> anyhow::Result<Vec<FeedSummary>> {
        Ok(sqlx::query_as(
            "SELECT f.id, COALESCE(f.title_override, f.title) AS title, f.folder_id,
                    COALESCE(SUM(a.read_at IS NULL AND a.id IS NOT NULL), 0) AS unread,
                    f.consecutive_failures >= ? AS failing
             FROM feeds f LEFT JOIN articles a ON a.feed_id = f.id
             WHERE f.unsubscribed_at IS NULL
             GROUP BY f.id
             ORDER BY 2 COLLATE NOCASE",
        )
        .bind(FAILING_THRESHOLD)
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn feed(&self, id: Id) -> anyhow::Result<Option<Feed>> {
        Ok(sqlx::query_as(
            "SELECT f.id, f.url, COALESCE(f.title_override, f.title) AS title,
                    f.title AS source_title, f.title_override, f.folder_id,
                    f.poll_interval_minutes, f.extract_content, f.epub_images, f.site_url,
                    f.icon_url, f.last_fetched_at, f.consecutive_failures, f.last_error,
                    f.unsubscribed_at IS NOT NULL AS unsubscribed, f.description, f.format,
                    fo.name AS folder_name
             FROM feeds f LEFT JOIN folders fo ON fo.id = f.folder_id WHERE f.id = ?",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await?)
    }

    pub async fn update_feed_settings(
        &self,
        id: Id,
        settings: &FeedSettings,
    ) -> anyhow::Result<()> {
        let title = settings
            .title_override
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let interval = settings.poll_interval_minutes.filter(|m| *m > 0);
        let folder = match settings.folder_id {
            Some(folder) if self.folder(folder).await?.is_some() => Some(folder),
            _ => None,
        };
        sqlx::query(
            "UPDATE feeds SET title_override = ?, folder_id = ?, poll_interval_minutes = ?,
                              extract_content = ?, epub_images = ?
             WHERE id = ?",
        )
        .bind(title)
        .bind(folder)
        .bind(interval)
        .bind(settings.extract_content)
        .bind(settings.epub_images)
        .bind(id)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Stop following a Feed and delete its Articles, except Starred ones.
    /// If any remain, the Feed is kept (unlisted, not polled) as their source.
    pub async fn unsubscribe(&self, id: Id) -> anyhow::Result<()> {
        let mut tx = self.db.begin().await?;
        sqlx::query("DELETE FROM articles WHERE feed_id = ? AND starred_at IS NULL")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let (kept,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM articles WHERE feed_id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if kept == 0 {
            sqlx::query("DELETE FROM feeds WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "UPDATE feeds SET unsubscribed_at = ?, folder_id = NULL, etag = NULL,
                                  last_modified = NULL
                 WHERE id = ?",
            )
            .bind(self.clock.now())
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Follow a previously unsubscribed Feed again (no-op otherwise).
    pub(super) async fn resubscribe(&self, id: Id) -> anyhow::Result<()> {
        sqlx::query("UPDATE feeds SET unsubscribed_at = NULL WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    async fn fetch_and_store(&self, feed: &PollState) -> Result<(), SubscribeError> {
        if feed.kind == KIND_STANDARD_SITE {
            return self.refresh_publication(feed.id, &feed.url).await;
        }
        // Until the format and description are known (Feeds stored before
        // they were recorded), fetch in full rather than accept a 304.
        let validators = if feed.format.is_some() {
            Validators {
                etag: feed.etag.clone(),
                last_modified: feed.last_modified.clone(),
            }
        } else {
            Validators::default()
        };
        let fetched = match self.fetcher.get_conditional(&feed.url, &validators).await? {
            Conditional::NotModified => return Ok(()),
            Conditional::Modified(fetched) => fetched,
        };
        let parsed = parse::syndication(&fetched.body, &fetched.url).map_err(|_| {
            SubscribeError::NotAFeed {
                url: feed.url.clone(),
            }
        })?;
        let now = self.clock.now();
        let mut tx = self.db.begin().await?;
        sqlx::query(
            // An imported name equal to the feed's own title is not a local
            // rename: drop it on the first fetch so the title tracks upstream.
            "UPDATE feeds SET title = COALESCE(?1, title),
                              title_override = CASE
                                  WHEN last_fetched_at IS NULL AND title_override = ?1 THEN NULL
                                  ELSE title_override END,
                              site_url = COALESCE(?2, site_url), icon_url = ?3,
                              etag = ?4, last_modified = ?5
             WHERE id = ?6",
        )
        .bind(&parsed.title)
        .bind(&parsed.site_url)
        .bind(&parsed.icon_url)
        .bind(&fetched.validators.etag)
        .bind(&fetched.validators.last_modified)
        .bind(feed.id)
        .execute(&mut *tx)
        .await?;
        record_details(
            &mut tx,
            feed.id,
            parsed.description.as_deref(),
            parsed.format,
        )
        .await?;
        store_articles(&mut tx, feed.id, parsed.articles, now).await?;
        tx.commit().await?;
        self.extract_pending(feed.id).await?;
        Ok(())
    }

    async fn record_success(&self, feed: &PollState) -> anyhow::Result<()> {
        let now = self.clock.now();
        sqlx::query(
            "UPDATE feeds SET consecutive_failures = 0, last_error = NULL,
                              last_fetched_at = ?, next_poll_at = ?
             WHERE id = ?",
        )
        .bind(now)
        .bind(now + self.interval(feed))
        .bind(feed.id)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    async fn record_failure(&self, feed: &PollState, error: &str) -> anyhow::Result<()> {
        let failures = feed.consecutive_failures + 1;
        let next_poll = self.clock.now() + backoff(self.interval(feed), failures);
        sqlx::query(
            "UPDATE feeds SET consecutive_failures = ?, last_error = ?, next_poll_at = ?
             WHERE id = ?",
        )
        .bind(failures)
        .bind(error)
        .bind(next_poll)
        .bind(feed.id)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    async fn poll_state(&self, id: Id) -> anyhow::Result<Option<PollState>> {
        Ok(sqlx::query_as(
            "SELECT id, url, kind, format, etag, last_modified, poll_interval_minutes,
                    consecutive_failures
             FROM feeds WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await?)
    }

    pub(super) fn default_interval(&self) -> Duration {
        Duration::minutes(self.settings.default_poll_interval_minutes.into())
    }

    fn interval(&self, feed: &PollState) -> Duration {
        feed.poll_interval_minutes
            .filter(|m| *m > 0)
            .map(Duration::minutes)
            .unwrap_or_else(|| self.default_interval())
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct PollState {
    id: Id,
    url: String,
    kind: String,
    /// NULL for Feeds stored before formats were recorded.
    format: Option<String>,
    etag: Option<String>,
    last_modified: Option<String>,
    poll_interval_minutes: Option<i64>,
    consecutive_failures: i64,
}

/// Delay before retrying after the `failures`-th consecutive failure:
/// doubling from twice the interval, capped at a day.
fn backoff(interval: Duration, failures: i64) -> Duration {
    let factor = 1_i32 << failures.clamp(1, 20);
    (interval * factor).min(MAX_BACKOFF)
}

pub(super) async fn store_articles(
    tx: &mut Transaction<'_, Sqlite>,
    feed_id: Id,
    articles: Vec<ParsedArticle>,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    let fetched_keys: std::collections::HashSet<String> =
        articles.iter().map(|a| a.identity_key.clone()).collect();
    for article in articles {
        let sort_at: DateTime<Utc> = article.published_at.unwrap_or(now);
        let stored: Option<(Id, Option<String>)> = sqlx::query_as(
            // Tombstoned Articles (deleted by retention) are not recreated.
            // New Articles of an extracting Feed are queued for extraction
            // when they have a link; updates never re-queue.
            "INSERT INTO articles (feed_id, identity_key, link, title, author, published_at,
                                   updated_at, feed_content, first_seen_at, sort_at,
                                   extraction_status)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                    (SELECT CASE WHEN extract_content AND ?3 IS NOT NULL THEN 'pending' END
                     FROM feeds WHERE id = ?1)
             WHERE NOT EXISTS (
                 SELECT 1 FROM article_tombstones WHERE feed_id = ?1 AND identity_key = ?2
             )
             ON CONFLICT (feed_id, identity_key) DO UPDATE SET
                link = excluded.link, title = excluded.title, author = excluded.author,
                published_at = excluded.published_at, updated_at = excluded.updated_at,
                feed_content = excluded.feed_content,
                sort_at = COALESCE(excluded.published_at, articles.sort_at)
             RETURNING id, extracted_content",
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
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((id, extracted)) = stored {
            let best = extracted.as_deref().unwrap_or(&article.content);
            search::index_article(tx, id, &article.title, best).await?;
        }
    }
    // Forget tombstones of items that have left the feed: if they come back
    // later, they are new again.
    let tombstones: Vec<(String,)> =
        sqlx::query_as("SELECT identity_key FROM article_tombstones WHERE feed_id = ?")
            .bind(feed_id)
            .fetch_all(&mut **tx)
            .await?;
    for (key,) in tombstones {
        if !fetched_keys.contains(&key) {
            sqlx::query("DELETE FROM article_tombstones WHERE feed_id = ? AND identity_key = ?")
                .bind(feed_id)
                .bind(&key)
                .execute(&mut **tx)
                .await?;
        }
    }
    Ok(())
}

/// Store a Feed's own description and its display format.
pub(super) async fn record_details(
    tx: &mut Transaction<'_, Sqlite>,
    feed_id: Id,
    description: Option<&str>,
    format: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE feeds SET description = ?, format = ? WHERE id = ?")
        .bind(description)
        .bind(format)
        .bind(feed_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) const KIND_STANDARD_SITE: &str = "standard_site";
pub(super) const KIND_SYNDICATION: &str = "syndication";

/// Domain-like text (`alice.example`) that could be an AT Protocol handle.
fn looks_like_handle(input: &str) -> bool {
    input.contains('.') && !input.contains(['/', ':', '@']) && !input.contains(char::is_whitespace)
}

fn fallback_title(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}
