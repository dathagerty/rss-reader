//! Listing, reading, and Read state of Articles.

use chrono::{DateTime, Utc};
use sqlx::AssertSqlSafe;

use super::{Core, Id};

pub const PAGE_SIZE: i64 = 50;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ArticleSummary {
    pub id: Id,
    pub feed_id: Id,
    pub feed_title: String,
    pub title: String,
    pub sort_at: DateTime<Utc>,
    pub is_read: bool,
    pub is_starred: bool,
    pub feed_has_icon: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Article {
    pub id: Id,
    pub feed_id: Id,
    pub feed_title: String,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub sort_at: DateTime<Utc>,
    /// Sanitised HTML as the Feed delivered it.
    pub feed_content: String,
    /// Sanitised HTML recovered from the Article's page, if extraction worked.
    pub extracted_content: Option<String>,
    /// Why extraction last failed, if it did.
    pub extraction_error: Option<String>,
    pub is_read: bool,
    pub is_starred: bool,
    /// Whether the Article's Feed wants images in EPUBs.
    pub feed_epub_images: bool,
}

impl Article {
    /// The best available body: Extracted Content, else Feed Content.
    pub fn content(&self) -> &str {
        self.extracted_content
            .as_deref()
            .unwrap_or(&self.feed_content)
    }
}

/// One page of a newest-first Article list.
pub struct ArticleList {
    pub articles: Vec<ArticleSummary>,
    pub page: Page,
    pub has_more: bool,
}

/// 1-based page number.
#[derive(Debug, Clone, Copy)]
pub struct Page(pub u32);

impl Page {
    pub(super) fn offset(self) -> i64 {
        i64::from(self.0.max(1) - 1) * PAGE_SIZE
    }
}

pub(super) const SUMMARY_COLUMNS: &str =
    "a.id, a.feed_id, COALESCE(f.title_override, f.title) AS feed_title,
                               a.title, a.sort_at, a.read_at IS NOT NULL AS is_read,
                               a.starred_at IS NOT NULL AS is_starred,
                               f.icon_url IS NOT NULL AS feed_has_icon";

impl Core {
    pub async fn unread_articles(&self, page: Page) -> anyhow::Result<ArticleList> {
        self.list_articles("a.read_at IS NULL", None, page).await
    }

    pub async fn feed_articles(&self, feed_id: Id, page: Page) -> anyhow::Result<ArticleList> {
        self.list_articles("a.feed_id = ?", Some(feed_id), page)
            .await
    }

    /// Newest-first page of Articles matching `filter` (a fixed SQL fragment
    /// with at most one `?`, bound to `param`).
    pub(super) async fn list_articles(
        &self,
        filter: &'static str,
        param: Option<Id>,
        page: Page,
    ) -> anyhow::Result<ArticleList> {
        let sql = format!(
            "SELECT {SUMMARY_COLUMNS} FROM articles a JOIN feeds f ON f.id = a.feed_id
             WHERE {filter}
             ORDER BY a.sort_at DESC, a.id DESC LIMIT ? OFFSET ?"
        );
        let mut query = sqlx::query_as(AssertSqlSafe(sql));
        if let Some(param) = param {
            query = query.bind(param);
        }
        let rows = query
            .bind(PAGE_SIZE + 1)
            .bind(page.offset())
            .fetch_all(&self.db)
            .await?;
        Ok(paged(rows, page))
    }

    pub async fn article(&self, id: Id) -> anyhow::Result<Option<Article>> {
        Ok(sqlx::query_as(
            "SELECT a.id, a.feed_id, COALESCE(f.title_override, f.title) AS feed_title,
                    a.title, a.link, a.author,
                    a.published_at, a.sort_at, a.feed_content, a.extracted_content, a.extraction_error,
                    a.read_at IS NOT NULL AS is_read,
                    a.starred_at IS NOT NULL AS is_starred, f.epub_images AS feed_epub_images
             FROM articles a JOIN feeds f ON f.id = a.feed_id WHERE a.id = ?",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await?)
    }

    pub async fn feed_unread_articles(
        &self,
        feed_id: Id,
        page: Page,
    ) -> anyhow::Result<ArticleList> {
        self.list_articles("a.read_at IS NULL AND a.feed_id = ?", Some(feed_id), page)
            .await
    }

    pub async fn starred_articles(&self, page: Page) -> anyhow::Result<ArticleList> {
        self.list_articles("a.starred_at IS NOT NULL", None, page)
            .await
    }

    /// Mark Articles Read or unread. Unknown ids are ignored.
    pub async fn set_read(&self, ids: &[Id], read: bool) -> anyhow::Result<()> {
        let now = self.clock.now();
        let mut tx = self.db.begin().await?;
        for id in ids {
            let sql = if read {
                "UPDATE articles SET read_at = ? WHERE id = ? AND read_at IS NULL"
            } else {
                "UPDATE articles SET read_at = NULL WHERE ?1 IS NOT NULL AND id = ?2"
            };
            sqlx::query(sql)
                .bind(now)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Star or unstar Articles. Unknown ids are ignored.
    pub async fn set_starred(&self, ids: &[Id], starred: bool) -> anyhow::Result<()> {
        let now = self.clock.now();
        let mut tx = self.db.begin().await?;
        for id in ids {
            let sql = if starred {
                "UPDATE articles SET starred_at = ? WHERE id = ? AND starred_at IS NULL"
            } else {
                "UPDATE articles SET starred_at = NULL WHERE ?1 IS NOT NULL AND id = ?2"
            };
            sqlx::query(sql)
                .bind(now)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Mark every unread Article in `scope` Read, but only those already
    /// known at `as_of` (when the owner saw the list), so Articles arriving
    /// in the meantime stay unread.
    pub async fn mark_all_read(&self, scope: Scope, as_of: DateTime<Utc>) -> anyhow::Result<()> {
        let (filter, param) = match scope {
            Scope::Unread => ("1 = 1 OR ? IS NULL", None),
            Scope::Feed(id) => ("feed_id = ?", Some(id)),
            Scope::Folder(id) => (
                "feed_id IN (SELECT id FROM feeds WHERE folder_id = ?)",
                Some(id),
            ),
        };
        let sql = format!(
            "UPDATE articles SET read_at = ? WHERE read_at IS NULL AND first_seen_at <= ? AND ({filter})"
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(self.clock.now())
            .bind(as_of)
            .bind(param)
            .execute(&self.db)
            .await?;
        Ok(())
    }
}

/// Which Articles a bulk action applies to.
#[derive(Debug, Clone, Copy)]
pub enum Scope {
    Unread,
    Feed(Id),
    Folder(Id),
}

pub(super) fn paged(mut rows: Vec<ArticleSummary>, page: Page) -> ArticleList {
    let has_more = rows.len() as i64 > PAGE_SIZE;
    rows.truncate(PAGE_SIZE as usize);
    ArticleList {
        articles: rows,
        page,
        has_more,
    }
}
