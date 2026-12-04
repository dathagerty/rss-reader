//! EPUBs of Articles for e-readers, with device-prepared images, cached on
//! disk per Article content version.

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use super::{Core, Id};
use crate::{epub, images};

/// Bump when EPUB output changes so cached files are rebuilt.
const EPUB_FORMAT_VERSION: &str = "2";

pub struct EpubFile {
    pub file_name: String,
    pub bytes: Vec<u8>,
}

impl Core {
    /// The EPUB of an Article, built (and cached) on demand. Never marks the
    /// Article Read.
    pub async fn article_epub(&self, id: Id) -> anyhow::Result<Option<EpubFile>> {
        let Some(article) = self.article(id).await? else {
            return Ok(None);
        };
        // The id keeps names unique (recurring titles) and stable.
        let file_name = format!("{}-{id}.epub", epub::file_stem(&article.title));
        let mut version = Sha256::new();
        for part in [
            EPUB_FORMAT_VERSION,
            &article.title,
            &article.feed_title,
            article.author.as_deref().unwrap_or(""),
            article.link.as_deref().unwrap_or(""),
            article.content(),
            if article.feed_epub_images {
                "images"
            } else {
                ""
            },
        ] {
            version.update(part.as_bytes());
            version.update([0]);
        }
        let version = &hex::encode(version.finalize())[..16];
        let dir = &self.settings.epub_cache_dir;
        let cached = dir.join(format!("{id}-{version}.epub"));
        if let Ok(bytes) = tokio::fs::read(&cached).await {
            return Ok(Some(EpubFile { file_name, bytes }));
        }

        let images = if article.feed_epub_images {
            self.prepare_images(
                article.content(),
                "images/",
                self.settings.epub_image_budget_bytes,
            )
            .await
            .0
        } else {
            Vec::new()
        };
        let bytes = epub::article(&article, &images)?;

        tokio::fs::create_dir_all(dir).await?;
        self.remove_cached_epubs(id).await;
        tokio::fs::write(&cached, &bytes).await?;
        Ok(Some(EpubFile { file_name, bytes }))
    }

    /// The Feed's icon prepared as a small grayscale JPEG for e-reader
    /// covers, cached on disk per icon URL.
    pub async fn feed_cover(&self, feed_id: Id) -> anyhow::Result<Option<Vec<u8>>> {
        let icon: Option<(Option<String>,)> =
            sqlx::query_as("SELECT icon_url FROM feeds WHERE id = ?")
                .bind(feed_id)
                .fetch_optional(&self.db)
                .await?;
        let Some((Some(icon_url),)) = icon else {
            return Ok(None);
        };
        let key = &hex::encode(Sha256::digest(icon_url.as_bytes()))[..16];
        let dir = self.settings.epub_cache_dir.with_file_name("cover-cache");
        let path = dir.join(format!("{feed_id}-{key}.jpg"));
        if let Ok(bytes) = tokio::fs::read(&path).await {
            return Ok(Some(bytes));
        }
        let Ok(fetched) = self.fetcher.get(&icon_url).await else {
            return Ok(None);
        };
        let Ok(Some(jpeg)) =
            tokio::task::spawn_blocking(move || images::for_eink(&fetched.body)).await
        else {
            return Ok(None);
        };
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(&path, &jpeg).await?;
        Ok(Some(jpeg))
    }

    /// Delete cached EPUBs of an Article (all versions).
    pub(super) async fn remove_cached_epubs(&self, id: Id) {
        let prefix = format!("{id}-");
        let Ok(mut entries) = tokio::fs::read_dir(&self.settings.epub_cache_dir).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }

    /// Fetch and convert the images an Article references, in order, until
    /// `budget` bytes are spent; returns them (named `{prefix}N.jpg`) and the
    /// bytes used. Failures are skipped.
    pub(super) async fn prepare_images(
        &self,
        html: &str,
        prefix: &str,
        budget: usize,
    ) -> (Vec<epub::Image>, usize) {
        let mut prepared = Vec::new();
        let mut spent = 0;
        let mut seen = HashMap::new();
        for src in epub::image_sources(html) {
            if seen.insert(src.clone(), ()).is_some() {
                continue;
            }
            let Ok(fetched) = self.fetcher.get(&src).await else {
                continue;
            };
            let Ok(Some(jpeg)) =
                tokio::task::spawn_blocking(move || images::for_eink(&fetched.body)).await
            else {
                continue;
            };
            if spent + jpeg.len() > budget {
                break;
            }
            spent += jpeg.len();
            prepared.push(epub::Image {
                src,
                path: format!("{prefix}{}.jpg", prepared.len() + 1),
                jpeg,
            });
        }
        (prepared, spent)
    }
}
