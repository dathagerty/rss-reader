//! Which Articles were downloaded to an e-reader, so they can be marked Read
//! from the device afterwards.

use sqlx::AssertSqlSafe;

use super::articles::{PAGE_SIZE, SUMMARY_COLUMNS, paged};
use super::{ArticleList, Core, Id, Page};

impl Core {
    /// Note that an Article's EPUB was downloaded (does not mark it Read).
    pub async fn record_download(&self, id: Id) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO downloads (article_id, downloaded_at) VALUES (?, ?)
             ON CONFLICT (article_id) DO UPDATE SET downloaded_at = excluded.downloaded_at",
        )
        .bind(id)
        .bind(self.clock.now())
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Downloaded Articles that are still unread, most recent download first.
    pub async fn downloaded_unread(&self, page: Page) -> anyhow::Result<ArticleList> {
        let sql = format!(
            "SELECT {SUMMARY_COLUMNS}
             FROM downloads d JOIN articles a ON a.id = d.article_id JOIN feeds f ON f.id = a.feed_id
             WHERE a.read_at IS NULL
             ORDER BY d.downloaded_at DESC, a.id DESC LIMIT ? OFFSET ?"
        );
        let rows = sqlx::query_as(AssertSqlSafe(sql))
            .bind(PAGE_SIZE + 1)
            .bind(page.offset())
            .fetch_all(&self.db)
            .await?;
        Ok(paged(rows, page))
    }
}
