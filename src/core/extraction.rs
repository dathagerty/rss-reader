//! Extracted Content: fetching an Article's page to recover its full text
//! when the Feed only carries a summary.

use super::{Core, Id, search};
use crate::{extract, sanitize};

/// Extracted text shorter than this is a stub (paywall notice, cookie
/// banner, navigation), not the Article.
const MIN_EXTRACTED_CHARS: usize = 250;

impl Core {
    /// Try extraction for every Article of `feed_id` still waiting for it.
    /// Each Article is attempted once; failures fall back to Feed Content.
    pub(super) async fn extract_pending(&self, feed_id: Id) -> anyhow::Result<()> {
        let pending: Vec<(Id,)> = sqlx::query_as(
            "SELECT id FROM articles WHERE feed_id = ? AND extraction_status = 'pending'",
        )
        .bind(feed_id)
        .fetch_all(&self.db)
        .await?;
        for (id,) in pending {
            self.extract_article(id).await?;
        }
        Ok(())
    }

    /// Retry extraction for one Article now (the owner's "re-extract").
    pub async fn re_extract(&self, id: Id) -> anyhow::Result<()> {
        self.extract_article(id).await
    }

    async fn extract_article(&self, id: Id) -> anyhow::Result<()> {
        let Some((title, link, feed_content)): Option<(String, Option<String>, String)> =
            sqlx::query_as("SELECT title, link, feed_content FROM articles WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.db)
                .await?
        else {
            return Ok(());
        };
        let outcome = match link {
            Some(link) => self.extract_from(&link, &feed_content).await,
            None => Err("the Article has no link to extract from".to_owned()),
        };
        let mut tx = self.db.begin().await?;
        match &outcome {
            Ok(html) => {
                sqlx::query(
                    "UPDATE articles SET extracted_content = ?, extraction_status = 'done',
                                         extraction_error = NULL WHERE id = ?",
                )
                .bind(html)
                .bind(id)
                .execute(&mut *tx)
                .await?;
                search::index_article(&mut tx, id, &title, html).await?;
            }
            Err(reason) => {
                sqlx::query(
                    "UPDATE articles SET extraction_status = 'failed', extraction_error = ?
                     WHERE id = ?",
                )
                .bind(reason)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    async fn extract_from(&self, link: &str, feed_content: &str) -> Result<String, String> {
        let page = self.fetcher.get(link).await.map_err(|e| e.to_string())?;
        let content_type = page.content_type.as_deref().unwrap_or("unknown type");
        if !(content_type.starts_with("text/html") || content_type.contains("xhtml")) {
            return Err(format!("the page is not HTML ({content_type})"));
        }
        let html = String::from_utf8_lossy(&page.body);
        let extracted = extract::main_content(&html, &page.url)?;
        let extracted_len = sanitize::html_to_text(&extracted).chars().count();
        let feed_len = sanitize::html_to_text(feed_content).chars().count();
        if extracted_len <= feed_len || extracted_len < MIN_EXTRACTED_CHARS {
            return Err(
                "the page had no more text than the Feed (paywalled or a teaser?)".to_owned(),
            );
        }
        Ok(extracted)
    }
}
