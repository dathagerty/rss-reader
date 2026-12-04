//! Digests: snapshots of several Articles delivered as one e-book (ADR 0004).

use chrono::{DateTime, Utc};

use super::{Article, Core, EpubFile, Id};
use crate::epub;

/// Which Articles a new Digest draws from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestScope {
    Unread,
    Starred,
    Folder(Id),
    Feed(Id),
}

impl DigestScope {
    /// `unread`, `starred`, `folder-3`, `feed-7`.
    pub fn parse(s: &str) -> Option<DigestScope> {
        match s {
            "unread" => Some(DigestScope::Unread),
            "starred" => Some(DigestScope::Starred),
            _ => {
                let (kind, id) = s.split_once('-')?;
                let id = id.parse().ok()?;
                match kind {
                    "folder" => Some(DigestScope::Folder(id)),
                    "feed" => Some(DigestScope::Feed(id)),
                    _ => None,
                }
            }
        }
    }

    pub fn slug(self) -> String {
        match self {
            DigestScope::Unread => "unread".into(),
            DigestScope::Starred => "starred".into(),
            DigestScope::Folder(id) => format!("folder-{id}"),
            DigestScope::Feed(id) => format!("feed-{id}"),
        }
    }

    fn parts(self) -> (&'static str, Option<Id>) {
        match self {
            DigestScope::Unread => ("unread", None),
            DigestScope::Starred => ("starred", None),
            DigestScope::Folder(id) => ("folder", Some(id)),
            DigestScope::Feed(id) => ("feed", Some(id)),
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DigestSummary {
    pub id: Id,
    pub label: String,
    pub created_at: DateTime<Utc>,
    pub articles: i64,
}

impl DigestSummary {
    /// "All unread · 2026-01-01"
    pub fn title(&self) -> String {
        format!("{} · {}", self.label, self.created_at.format("%Y-%m-%d"))
    }

    pub fn file_name(&self) -> String {
        format!(
            "digest-{}-{}-{}.epub",
            epub::file_stem(&self.label),
            self.created_at.format("%Y-%m-%d"),
            self.id
        )
    }
}

impl Core {
    /// Snapshot the newest Articles in `scope` as a new Digest. `None` if the
    /// scope's Folder or Feed doesn't exist. Marks nothing Read.
    pub async fn create_digest(&self, scope: DigestScope) -> anyhow::Result<Option<Id>> {
        let label = match scope {
            DigestScope::Unread => "All unread".to_owned(),
            DigestScope::Starred => "Starred".to_owned(),
            DigestScope::Folder(id) => match self.folder(id).await? {
                Some(folder) => folder.name,
                None => return Ok(None),
            },
            DigestScope::Feed(id) => match self.feed(id).await? {
                Some(feed) => feed.title,
                None => return Ok(None),
            },
        };
        let filter = match scope {
            DigestScope::Unread => "a.read_at IS NULL AND ?1 IS NULL",
            DigestScope::Starred => "a.starred_at IS NOT NULL AND ?1 IS NULL",
            DigestScope::Folder(_) => "a.read_at IS NULL AND f.folder_id = ?1",
            DigestScope::Feed(_) => "a.read_at IS NULL AND a.feed_id = ?1",
        };
        let (kind, scope_id) = scope.parts();
        let mut tx = self.db.begin().await?;
        let (digest_id,): (Id,) = sqlx::query_as(
            "INSERT INTO digests (scope, scope_id, label, created_at) VALUES (?, ?, ?, ?) RETURNING id",
        )
        .bind(kind)
        .bind(scope_id)
        .bind(&label)
        .bind(self.clock.now())
        .fetch_one(&mut *tx)
        .await?;
        let sql = format!(
            "INSERT INTO digest_articles (digest_id, article_id)
             SELECT ?2, a.id FROM articles a JOIN feeds f ON f.id = a.feed_id
             WHERE {filter}
             ORDER BY a.sort_at DESC, a.id DESC LIMIT ?3"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(scope_id)
            .bind(digest_id)
            .bind(self.settings.digest_size)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(digest_id))
    }

    /// Digests, newest first.
    pub async fn digests(&self) -> anyhow::Result<Vec<DigestSummary>> {
        Ok(sqlx::query_as(
            "SELECT d.id, d.label, d.created_at, COUNT(da.article_id) AS articles
             FROM digests d LEFT JOIN digest_articles da ON da.digest_id = d.id
             GROUP BY d.id ORDER BY d.created_at DESC, d.id DESC",
        )
        .fetch_all(&self.db)
        .await?)
    }

    pub async fn digest(&self, id: Id) -> anyhow::Result<Option<DigestSummary>> {
        Ok(sqlx::query_as(
            "SELECT d.id, d.label, d.created_at, COUNT(da.article_id) AS articles
             FROM digests d LEFT JOIN digest_articles da ON da.digest_id = d.id
             WHERE d.id = ? GROUP BY d.id",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await?)
    }

    /// Mark exactly the Digest's Articles Read.
    pub async fn mark_digest_read(&self, id: Id) -> anyhow::Result<()> {
        let members = self.digest_member_ids(id).await?;
        self.set_read(&members, true).await
    }

    /// The Digest's EPUB: one section per Feed (alphabetical), its Articles
    /// as chapters oldest to newest. Built once and kept, so downloading it
    /// again yields the same book.
    pub async fn digest_epub(&self, id: Id) -> anyhow::Result<Option<EpubFile>> {
        let Some(digest) = self.digest(id).await? else {
            return Ok(None);
        };
        let file_name = digest.file_name();
        let dir = &self.settings.epub_cache_dir;
        let cached = dir.join(format!("digest-{id}.epub"));
        if let Ok(bytes) = tokio::fs::read(&cached).await {
            return Ok(Some(EpubFile { file_name, bytes }));
        }

        let mut articles: Vec<Article> = Vec::new();
        for member in self.digest_member_ids(id).await? {
            if let Some(article) = self.article(member).await? {
                articles.push(article);
            }
        }
        articles.sort_by(|a, b| {
            a.feed_title
                .to_lowercase()
                .cmp(&b.feed_title.to_lowercase())
                .then(a.feed_id.cmp(&b.feed_id))
                .then(a.sort_at.cmp(&b.sort_at))
                .then(a.id.cmp(&b.id))
        });
        let mut budget = self.settings.epub_image_budget_bytes * 3;
        let mut chapters = Vec::new();
        for (n, article) in articles.into_iter().enumerate() {
            let images = if article.feed_epub_images {
                let (images, spent) = self
                    .prepare_images(article.content(), &format!("images/{}-", n + 1), budget)
                    .await;
                budget -= spent;
                images
            } else {
                Vec::new()
            };
            chapters.push((article, images));
        }
        let bytes = epub::digest(&digest.title(), &chapters)?;
        tokio::fs::create_dir_all(dir).await?;
        tokio::fs::write(&cached, &bytes).await?;
        Ok(Some(EpubFile { file_name, bytes }))
    }

    /// Delete Digests none of whose Articles remain (after retention).
    pub(super) async fn prune_empty_digests(&self) -> anyhow::Result<()> {
        let pruned: Vec<(Id,)> = sqlx::query_as(
            "DELETE FROM digests WHERE id NOT IN (SELECT digest_id FROM digest_articles)
             RETURNING id",
        )
        .fetch_all(&self.db)
        .await?;
        for (id,) in pruned {
            let path = self
                .settings
                .epub_cache_dir
                .join(format!("digest-{id}.epub"));
            let _ = tokio::fs::remove_file(path).await;
        }
        Ok(())
    }

    async fn digest_member_ids(&self, id: Id) -> anyhow::Result<Vec<Id>> {
        let rows: Vec<(Id,)> =
            sqlx::query_as("SELECT article_id FROM digest_articles WHERE digest_id = ?")
                .bind(id)
                .fetch_all(&self.db)
                .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }
}
