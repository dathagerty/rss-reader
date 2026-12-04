//! Importing and exporting subscriptions as OPML.

use super::feeds::{KIND_STANDARD_SITE, KIND_SYNDICATION};
use super::folders::is_unique_violation;
use super::{Core, Id};
use crate::opml::{self, ExportFeed, NotOpml};
use crate::standard_site::{AtUri, PUBLICATION};

#[derive(Debug, Default)]
pub struct ImportReport {
    pub added: Vec<String>,
    pub skipped: Vec<String>,
    /// (title or URL, reason)
    pub failed: Vec<(String, String)>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    NotOpml(#[from] NotOpml),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<sqlx::Error> for ImportError {
    fn from(e: sqlx::Error) -> Self {
        ImportError::Other(e.into())
    }
}

impl Core {
    /// Subscribe to every feed in an OPML file without fetching them now;
    /// they are due for polling immediately. Feeds already followed are
    /// skipped. The outline's name is kept as the local name unless the
    /// first fetch shows it is just the feed's own title.
    pub async fn import_opml(&self, xml: &str) -> Result<ImportReport, ImportError> {
        let mut report = ImportReport::default();
        let now = self.clock.now();
        for feed in opml::parse(xml)? {
            let label = feed.title.clone().unwrap_or_else(|| feed.url.clone());
            let (url, kind) = match classify(&feed.url) {
                Ok(found) => found,
                Err(reason) => {
                    report.failed.push((label, reason.into()));
                    continue;
                }
            };
            let existing = match self.feed_id_by_url(&url).await? {
                Some(id) => Some(id),
                None => self.feed_id_by_url(&feed.url).await?,
            };
            if let Some(id) = existing {
                // A Feed kept only for its Starred Articles is followed again.
                if self.feed(id).await?.is_some_and(|f| f.unsubscribed) {
                    self.resubscribe(id).await?;
                    report.added.push(label);
                } else {
                    report.skipped.push(label);
                }
                continue;
            }
            let folder_id = match &feed.folder {
                Some(name) => Some(self.folder_named(name).await?),
                None => None,
            };
            let fallback = url::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| url.clone());
            sqlx::query(
                "INSERT INTO feeds (url, kind, title, title_override, site_url, folder_id,
                                    created_at, next_poll_at, extract_content)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&url)
            .bind(kind)
            .bind(feed.title.as_deref().unwrap_or(&fallback))
            .bind(&feed.title)
            .bind(&feed.site_url)
            .bind(folder_id)
            .bind(now)
            .bind(now)
            // Publications extract full text by default, as when added by hand.
            .bind(kind == KIND_STANDARD_SITE)
            .execute(&self.db)
            .await?;
            report.added.push(label);
        }
        Ok(report)
    }

    pub async fn export_opml(&self) -> anyhow::Result<String> {
        let rows: Vec<(String, String, Option<String>, Option<Id>)> = sqlx::query_as(
            "SELECT url, COALESCE(title_override, title), site_url, folder_id FROM feeds
             WHERE unsubscribed_at IS NULL
             ORDER BY COALESCE(title_override, title) COLLATE NOCASE",
        )
        .fetch_all(&self.db)
        .await?;
        let mut feeds: Vec<(Option<Id>, ExportFeed)> = rows
            .into_iter()
            .map(|(url, title, site_url, folder)| {
                (
                    folder,
                    ExportFeed {
                        url,
                        title,
                        site_url,
                    },
                )
            })
            .collect();
        let mut folders = Vec::new();
        for folder in self.folders().await? {
            let (inside, rest): (Vec<_>, Vec<_>) =
                feeds.into_iter().partition(|(f, _)| *f == Some(folder.id));
            feeds = rest;
            folders.push((folder.name, inside.into_iter().map(|(_, f)| f).collect()));
        }
        let unfiled: Vec<ExportFeed> = feeds.into_iter().map(|(_, f)| f).collect();
        Ok(opml::render(
            &folders,
            &unfiled,
            &self.clock.now().to_rfc2822(),
        ))
    }

    /// The Folder with this name (case-insensitive), created if needed.
    async fn folder_named(&self, name: &str) -> anyhow::Result<Id> {
        let lookup = || async {
            sqlx::query_as::<_, (Id,)>("SELECT id FROM folders WHERE name = ?")
                .bind(name.trim())
                .fetch_optional(&self.db)
                .await
        };
        if let Some((id,)) = lookup().await? {
            return Ok(id);
        }
        match sqlx::query_as::<_, (Id,)>(
            "INSERT INTO folders (name, created_at) VALUES (?, ?) RETURNING id",
        )
        .bind(name.trim())
        .bind(self.clock.now())
        .fetch_one(&self.db)
        .await
        {
            Ok((id,)) => Ok(id),
            Err(e) if is_unique_violation(&e) => {
                Ok(lookup().await?.map(|(id,)| id).unwrap_or_default())
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// The URL to follow and its Feed kind: http(s) feeds, or at:// URIs of
/// standard.site Publications.
fn classify(raw: &str) -> Result<(String, &'static str), &'static str> {
    let raw = raw.trim();
    if raw.starts_with("at://") {
        return match AtUri::parse(raw) {
            Some(at) if at.collection == PUBLICATION => Ok((raw.to_owned(), KIND_STANDARD_SITE)),
            _ => Err("not a standard.site Publication"),
        };
    }
    url::Url::parse(raw)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| (u.to_string(), KIND_SYNDICATION))
        .ok_or("not an http(s) or at:// URL")
}
