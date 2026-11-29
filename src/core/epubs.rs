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
        let file_name = format!("{}.epub", epub::file_stem(&article.title));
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
            self.prepare_images(article.content()).await
        } else {
            Vec::new()
        };
        let bytes = epub::article(&article, &images)?;

        tokio::fs::create_dir_all(dir).await?;
        self.remove_cached_epubs(id).await;
        tokio::fs::write(&cached, &bytes).await?;
        Ok(Some(EpubFile { file_name, bytes }))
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
    /// the per-Article budget is spent. Failures are skipped.
    async fn prepare_images(&self, html: &str) -> Vec<epub::Image> {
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
            if spent + jpeg.len() > self.settings.epub_image_budget_bytes {
                break;
            }
            spent += jpeg.len();
            prepared.push(epub::Image {
                src,
                path: format!("images/{}.jpg", prepared.len() + 1),
                jpeg,
            });
        }
        prepared
    }
}
