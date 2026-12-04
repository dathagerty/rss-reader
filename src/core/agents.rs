//! Agent (MCP) access: per-agent tokens, and the views of Feeds and
//! Articles that agents read. Nothing here marks anything Read.

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use sqlx::{QueryBuilder, Sqlite};

use super::articles::PAGE_SIZE;
use super::{Core, Id, Page};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AgentToken {
    pub id: Id,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AgentFeed {
    pub id: Id,
    pub title: String,
    pub kind: String,
    pub url: String,
    pub folder_id: Option<Id>,
    pub folder: Option<String>,
    pub unread: i64,
}

/// Filters for listing Articles to an agent; all optional.
#[derive(Debug, Clone, Default)]
pub struct ArticleQuery {
    pub feed_id: Option<Id>,
    pub folder_id: Option<Id>,
    pub unread_only: bool,
    pub starred_only: bool,
    pub since: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AgentArticle {
    pub id: Id,
    pub feed_id: Id,
    pub feed_title: String,
    pub title: String,
    pub link: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub is_read: bool,
    pub is_starred: bool,
    /// Best available content (HTML); used for excerpts, never listed whole.
    pub body: String,
}

impl Core {
    /// Create a token for an agent; the secret is returned only now.
    pub async fn create_agent_token(&self, name: &str) -> anyhow::Result<String> {
        let name = name.trim();
        let name = if name.is_empty() { "Agent" } else { name };
        let secret = format!("rr_{}", hex::encode(rand::random::<[u8; 32]>()));
        sqlx::query("INSERT INTO agent_tokens (name, token_hash, created_at) VALUES (?, ?, ?)")
            .bind(name)
            .bind(hash(&secret))
            .bind(self.clock.now())
            .execute(&self.db)
            .await?;
        Ok(secret)
    }

    pub async fn agent_tokens(&self) -> anyhow::Result<Vec<AgentToken>> {
        Ok(sqlx::query_as(
            "SELECT id, name, created_at, last_used_at FROM agent_tokens
             WHERE revoked_at IS NULL ORDER BY created_at DESC, id DESC",
        )
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn revoke_agent_token(&self, id: Id) -> anyhow::Result<()> {
        sqlx::query("UPDATE agent_tokens SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(self.clock.now())
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// The token's id if `secret` is a live token; records its use.
    pub async fn verify_agent_token(&self, secret: &str) -> anyhow::Result<Option<Id>> {
        Ok(sqlx::query_as::<_, (Id,)>(
            "UPDATE agent_tokens SET last_used_at = ?
             WHERE token_hash = ? AND revoked_at IS NULL RETURNING id",
        )
        .bind(self.clock.now())
        .bind(hash(secret))
        .fetch_optional(&self.db)
        .await?
        .map(|(id,)| id))
    }

    pub async fn agent_feeds(&self) -> anyhow::Result<Vec<AgentFeed>> {
        Ok(sqlx::query_as(
            "SELECT f.id, COALESCE(f.title_override, f.title) AS title, f.kind, f.url,
                    f.folder_id, fo.name AS folder,
                    COALESCE(SUM(a.read_at IS NULL AND a.id IS NOT NULL), 0) AS unread
             FROM feeds f
             LEFT JOIN folders fo ON fo.id = f.folder_id
             LEFT JOIN articles a ON a.feed_id = f.id
             WHERE f.unsubscribed_at IS NULL
             GROUP BY f.id ORDER BY 2 COLLATE NOCASE",
        )
        .fetch_all(&self.db)
        .await?)
    }

    /// Newest-first page of Articles matching `query`; `has_more` tells
    /// whether another page exists.
    pub async fn agent_articles(
        &self,
        query: &ArticleQuery,
        page: Page,
    ) -> anyhow::Result<(Vec<AgentArticle>, bool)> {
        let mut sql: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT a.id, a.feed_id, COALESCE(f.title_override, f.title) AS feed_title, a.title,
                    a.link, a.published_at, a.read_at IS NOT NULL AS is_read,
                    a.starred_at IS NOT NULL AS is_starred,
                    COALESCE(a.extracted_content, a.feed_content) AS body
             FROM articles a JOIN feeds f ON f.id = a.feed_id WHERE 1 = 1",
        );
        if let Some(feed) = query.feed_id {
            sql.push(" AND a.feed_id = ").push_bind(feed);
        }
        if let Some(folder) = query.folder_id {
            sql.push(" AND f.folder_id = ").push_bind(folder);
        }
        if query.unread_only {
            sql.push(" AND a.read_at IS NULL");
        }
        if query.starred_only {
            sql.push(" AND a.starred_at IS NOT NULL");
        }
        if let Some(since) = query.since {
            sql.push(" AND a.sort_at >= ").push_bind(since);
        }
        sql.push(" ORDER BY a.sort_at DESC, a.id DESC LIMIT ")
            .push_bind(PAGE_SIZE + 1)
            .push(" OFFSET ")
            .push_bind(page.offset());
        let mut rows: Vec<AgentArticle> = sql.build_query_as().fetch_all(&self.db).await?;
        let has_more = rows.len() as i64 > PAGE_SIZE;
        rows.truncate(PAGE_SIZE as usize);
        Ok((rows, has_more))
    }
}

impl Core {
    /// Which of `ids` are Articles that exist.
    pub async fn existing_article_ids(&self, ids: &[Id]) -> anyhow::Result<Vec<Id>> {
        let mut found = Vec::new();
        for id in ids {
            if sqlx::query_as::<_, (Id,)>("SELECT id FROM articles WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.db)
                .await?
                .is_some()
            {
                found.push(*id);
            }
        }
        Ok(found)
    }

    pub async fn agent_feed(&self, id: Id) -> anyhow::Result<Option<AgentFeed>> {
        Ok(self.agent_feeds().await?.into_iter().find(|f| f.id == id))
    }
}

fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}
