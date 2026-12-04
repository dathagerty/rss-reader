//! Moving between Articles within the list the owner came from.

use chrono::{DateTime, Utc};
use sqlx::{QueryBuilder, Sqlite};

use super::{Core, Id, Page};

/// The list an Article was opened from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListContext {
    Unread,
    Feed(Id),
    Folder(Id),
    Starred,
    Search(String),
}

impl ListContext {
    /// From the `from` (and `q`) query parameters; unknown → Unread.
    pub fn parse(from: Option<&str>, query: Option<&str>) -> ListContext {
        let from = from.unwrap_or("unread");
        if from == "search" {
            return ListContext::Search(query.unwrap_or_default().to_owned());
        }
        if from == "starred" {
            return ListContext::Starred;
        }
        let id = |prefix: &str| from.strip_prefix(prefix)?.parse().ok();
        if let Some(id) = id("feed-") {
            ListContext::Feed(id)
        } else if let Some(id) = id("folder-") {
            ListContext::Folder(id)
        } else {
            ListContext::Unread
        }
    }

    /// Query string (with leading `?`) that carries this context in links.
    pub fn query_string(&self) -> String {
        match self {
            ListContext::Unread => "?from=unread".into(),
            ListContext::Feed(id) => format!("?from=feed-{id}"),
            ListContext::Folder(id) => format!("?from=folder-{id}"),
            ListContext::Starred => "?from=starred".into(),
            ListContext::Search(q) => {
                let q: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
                format!("?from=search&q={q}")
            }
        }
    }
}

/// Search results considered when moving through them.
const SEARCH_PAGES: u32 = 4;

impl Core {
    /// The Articles before (newer / better match) and after the given one
    /// in `context`.
    pub async fn neighbours(
        &self,
        article: Id,
        context: &ListContext,
    ) -> anyhow::Result<(Option<Id>, Option<Id>)> {
        if let ListContext::Search(query) = context {
            let mut ids = Vec::new();
            for page in 1..=SEARCH_PAGES {
                let results = self.search(query, Page(page), false).await?;
                ids.extend(results.hits.iter().map(|h| h.id));
                if !results.has_more {
                    break;
                }
            }
            let Some(at) = ids.iter().position(|id| *id == article) else {
                return Ok((None, None));
            };
            return Ok((at.checked_sub(1).map(|i| ids[i]), ids.get(at + 1).copied()));
        }
        let position: Option<(DateTime<Utc>, Id)> =
            sqlx::query_as("SELECT sort_at, id FROM articles WHERE id = ?")
                .bind(article)
                .fetch_optional(&self.db)
                .await?;
        let Some((sort_at, id)) = position else {
            return Ok((None, None));
        };
        let previous = self.adjacent(context, sort_at, id, false).await?;
        let next = self.adjacent(context, sort_at, id, true).await?;
        Ok((previous, next))
    }

    /// The nearest Article in `context` after (`older`) or before the
    /// position (sort_at, id) in newest-first order.
    async fn adjacent(
        &self,
        context: &ListContext,
        sort_at: DateTime<Utc>,
        id: Id,
        older: bool,
    ) -> anyhow::Result<Option<Id>> {
        let mut sql: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT a.id FROM articles a JOIN feeds f ON f.id = a.feed_id WHERE ",
        );
        match context {
            ListContext::Unread => {
                sql.push("a.read_at IS NULL");
            }
            ListContext::Starred => {
                sql.push("a.starred_at IS NOT NULL");
            }
            ListContext::Feed(feed) => {
                sql.push("a.feed_id = ").push_bind(*feed);
            }
            ListContext::Folder(folder) => {
                // Same as the Folder page: its unread Articles.
                sql.push("a.read_at IS NULL AND f.folder_id = ")
                    .push_bind(*folder);
            }
            ListContext::Search(_) => unreachable!("search handled by rank"),
        }
        let (cmp, order) = if older { ("<", "DESC") } else { (">", "ASC") };
        sql.push(format!(" AND (a.sort_at {cmp} "))
            .push_bind(sort_at)
            .push(" OR (a.sort_at = ")
            .push_bind(sort_at)
            .push(format!(" AND a.id {cmp} "))
            .push_bind(id)
            .push(format!(
                ")) ORDER BY a.sort_at {order}, a.id {order} LIMIT 1"
            ));
        let row: Option<(Id,)> = sql.build_query_as().fetch_optional(&self.db).await?;
        Ok(row.map(|(id,)| id))
    }
}
