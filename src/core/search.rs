//! Full-text search over Articles (SQLite FTS5).

use chrono::{DateTime, Utc};
use sqlx::{Sqlite, SqliteConnection};

use super::articles::PAGE_SIZE;
use super::{Core, Id, Page};
use crate::sanitize;

/// Marks the start/end of a matched term in snippets; private-use code
/// points so they can't collide with Article text before escaping.
const MARK_START: char = '\u{E000}';
const MARK_END: char = '\u{E001}';

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SearchHit {
    pub id: Id,
    pub feed_id: Id,
    pub feed_title: String,
    pub title: String,
    pub sort_at: DateTime<Utc>,
    pub is_read: bool,
    pub feed_has_icon: bool,
    /// Raw snippet with MARK_START/MARK_END around matches.
    snippet: String,
}

impl SearchHit {
    /// Excerpt as plain text (match markers removed).
    pub fn snippet_text(&self) -> String {
        self.snippet.replace([MARK_START, MARK_END], "")
    }

    /// Excerpt as safe HTML with matches wrapped in `<mark>`.
    pub fn snippet_html(&self) -> String {
        ammonia::clean_text(&self.snippet)
            .replace(MARK_START, "<mark>")
            .replace(MARK_END, "</mark>")
    }
}

pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub page: Page,
    pub has_more: bool,
}

impl Core {
    /// Articles matching every word of `query`, best matches first. With
    /// `unread_or_starred`, Read Articles are left out unless Starred.
    pub async fn search(
        &self,
        query: &str,
        page: Page,
        unread_or_starred: bool,
    ) -> anyhow::Result<SearchResults> {
        let Some(fts_query) = to_fts_query(query) else {
            return Ok(SearchResults {
                hits: Vec::new(),
                page,
                has_more: false,
            });
        };
        let mut hits: Vec<SearchHit> = sqlx::query_as(
            "SELECT a.id, a.feed_id, COALESCE(f.title_override, f.title) AS feed_title, a.title,
                    a.sort_at, a.read_at IS NOT NULL AS is_read,
                    f.icon_url IS NOT NULL AS feed_has_icon,
                    snippet(articles_fts, 1, ?, ?, '…', 24) AS snippet
             FROM articles_fts
             JOIN articles a ON a.id = articles_fts.rowid
             JOIN feeds f ON f.id = a.feed_id
             WHERE articles_fts MATCH ?
               AND (NOT ? OR a.read_at IS NULL OR a.starred_at IS NOT NULL)
             ORDER BY bm25(articles_fts, 10.0, 1.0), a.sort_at DESC
             LIMIT ? OFFSET ?",
        )
        .bind(MARK_START.to_string())
        .bind(MARK_END.to_string())
        .bind(fts_query)
        .bind(unread_or_starred)
        .bind(PAGE_SIZE + 1)
        .bind(page.offset())
        .fetch_all(&self.db)
        .await?;
        let has_more = hits.len() as i64 > PAGE_SIZE;
        hits.truncate(PAGE_SIZE as usize);
        Ok(SearchResults {
            hits,
            page,
            has_more,
        })
    }

    /// Index any Articles missing from the search index (e.g. stored before
    /// the index existed).
    pub(super) async fn index_missing_articles(&self) -> anyhow::Result<()> {
        let missing: Vec<(Id, String, String)> = sqlx::query_as(
            "SELECT id, title, COALESCE(extracted_content, feed_content) FROM articles
             WHERE id NOT IN (SELECT rowid FROM articles_fts)",
        )
        .fetch_all(&self.db)
        .await?;
        let mut tx = self.db.begin().await?;
        for (id, title, html) in missing {
            index_article(&mut tx, id, &title, &html).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// (Re)index one Article from its title and best available HTML content.
pub(super) async fn index_article(
    conn: &mut SqliteConnection,
    id: Id,
    title: &str,
    html: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query::<Sqlite>("DELETE FROM articles_fts WHERE rowid = ?")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query::<Sqlite>("INSERT INTO articles_fts (rowid, title, body) VALUES (?, ?, ?)")
        .bind(id)
        .bind(title)
        .bind(sanitize::html_to_text(html))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Turn free text into an FTS5 query where every word must match, treating
/// all input literally (no operators, columns, or syntax errors).
fn to_fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" AND "))
}
