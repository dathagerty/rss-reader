//! Retention: Read Articles expire, unread ones are capped per Feed, and
//! Starred Articles are kept forever.

use chrono::Duration;

use super::{Core, Id};

/// Retention runs at most this often.
const RETENTION_EVERY: Duration = Duration::hours(1);

impl Core {
    /// Apply retention if it hasn't run in the last hour.
    pub async fn apply_retention_if_due(&self) -> anyhow::Result<()> {
        let now = self.clock.now();
        {
            let mut last = self.last_retention.lock().unwrap();
            if last.is_some_and(|at| now - at < RETENTION_EVERY) {
                return Ok(());
            }
            *last = Some(now);
        }
        self.apply_retention().await
    }

    async fn apply_retention(&self) -> anyhow::Result<()> {
        let now = self.clock.now();
        let cutoff = now - Duration::days(self.settings.retention_days.into());
        let mut tx = self.db.begin().await?;
        let mut deleted: Vec<(Id, Id, String)> = sqlx::query_as(
            "DELETE FROM articles
             WHERE starred_at IS NULL AND read_at IS NOT NULL AND read_at <= ?
             RETURNING id, feed_id, identity_key",
        )
        .bind(cutoff)
        .fetch_all(&mut *tx)
        .await?;
        deleted.extend(
            sqlx::query_as::<_, (Id, Id, String)>(
                "DELETE FROM articles WHERE id IN (
                    SELECT id FROM (
                        SELECT id, ROW_NUMBER() OVER (
                            PARTITION BY feed_id ORDER BY sort_at DESC, id DESC
                        ) AS position
                        FROM articles WHERE read_at IS NULL AND starred_at IS NULL
                    ) WHERE position > ?
                 )
                 RETURNING id, feed_id, identity_key",
            )
            .bind(self.settings.unread_cap_per_feed)
            .fetch_all(&mut *tx)
            .await?,
        );
        for (_, feed_id, identity_key) in &deleted {
            sqlx::query(
                "INSERT INTO article_tombstones (feed_id, identity_key, deleted_at) VALUES (?, ?, ?)
                 ON CONFLICT DO NOTHING",
            )
            .bind(feed_id)
            .bind(identity_key)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        for (id, _, _) in &deleted {
            self.remove_cached_epubs(*id).await;
        }
        if !deleted.is_empty() {
            tracing::info!(count = deleted.len(), "retention deleted Articles");
        }
        self.prune_empty_digests().await
    }
}
