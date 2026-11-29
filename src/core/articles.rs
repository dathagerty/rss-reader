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
    /// Sanitised HTML.
    pub feed_content: String,
    pub is_read: bool,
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

const SUMMARY_COLUMNS: &str = "a.id, a.feed_id, COALESCE(f.title_override, f.title) AS feed_title,
                               a.title, a.sort_at, a.read_at IS NOT NULL AS is_read";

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
                    a.published_at, a.feed_content, a.read_at IS NOT NULL AS is_read
             FROM articles a JOIN feeds f ON f.id = a.feed_id WHERE a.id = ?",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await?)
    }

    /// Mark Articles Read. Unknown ids are ignored.
    pub async fn mark_read(&self, ids: &[Id]) -> anyhow::Result<()> {
        let now = self.clock.now();
        for id in ids {
            sqlx::query("UPDATE articles SET read_at = ? WHERE id = ? AND read_at IS NULL")
                .bind(now)
                .bind(id)
                .execute(&self.db)
                .await?;
        }
        Ok(())
    }
}

fn paged(mut rows: Vec<ArticleSummary>, page: Page) -> ArticleList {
    let has_more = rows.len() as i64 > PAGE_SIZE;
    rows.truncate(PAGE_SIZE as usize);
    ArticleList {
        articles: rows,
        page,
        has_more,
    }
}
