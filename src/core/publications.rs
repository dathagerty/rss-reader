//! standard.site Publications followed as Feeds (ADR 0002): polled by
//! listing the publisher's PDS, never via the firehose.

use super::feeds::{KIND_STANDARD_SITE, SubscribeError, record_details, store_articles};
use super::{Candidate, Core, FeedFormat, Id};
use crate::standard_site::{AtUri, Publication};

impl Core {
    /// Follow a Publication by its at:// URI and store its Documents.
    pub(super) async fn subscribe_publication(&self, uri: &str) -> Result<Id, SubscribeError> {
        let publication = self.atproto.publication(uri).await?;
        if let Some(id) = self.feed_id_by_url(&publication.uri).await? {
            self.resubscribe(id).await?;
            self.refresh_feed(id).await?;
            return Ok(id);
        }
        let documents = self.atproto.documents(&publication).await?;
        let now = self.clock.now();
        let mut tx = self.db.begin().await?;
        let (id,): (Id,) = sqlx::query_as(
            "INSERT INTO feeds (url, kind, title, site_url, icon_url, created_at, last_fetched_at,
                                next_poll_at, extract_content, publication_did, publication_pds,
                                publication_url)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?) RETURNING id",
        )
        .bind(&publication.uri)
        .bind(KIND_STANDARD_SITE)
        .bind(&publication.name)
        .bind(&publication.url)
        .bind(&publication.icon_url)
        .bind(now)
        .bind(now)
        .bind(now + self.default_interval())
        .bind(&publication.did)
        .bind(&publication.pds)
        .bind(&publication.url)
        .fetch_one(&mut *tx)
        .await?;
        record_details(
            &mut tx,
            id,
            publication.description.as_deref(),
            FeedFormat::StandardSite.label(),
        )
        .await?;
        store_articles(&mut tx, id, documents, now).await?;
        tx.commit().await?;
        if let Err(err) = self.extract_pending(id).await {
            tracing::warn!(feed = id, error = %err, "extraction failed");
        }
        Ok(id)
    }

    /// Re-read a Publication record and its Documents.
    pub(super) async fn refresh_publication(
        &self,
        id: Id,
        uri: &str,
    ) -> Result<(), SubscribeError> {
        let publication: Publication = self.atproto.publication(uri).await?;
        let documents = self.atproto.documents(&publication).await?;
        let now = self.clock.now();
        let mut tx = self.db.begin().await?;
        sqlx::query(
            // As for syndication feeds: an imported name equal to the
            // Publication's own is not a local rename; drop it on first fetch.
            "UPDATE feeds SET title = ?1,
                              title_override = CASE
                                  WHEN last_fetched_at IS NULL AND title_override = ?1 THEN NULL
                                  ELSE title_override END,
                              site_url = ?2, icon_url = ?3, publication_did = ?4,
                              publication_pds = ?5, publication_url = ?6
             WHERE id = ?7",
        )
        .bind(&publication.name)
        .bind(&publication.url)
        .bind(&publication.icon_url)
        .bind(&publication.did)
        .bind(&publication.pds)
        .bind(&publication.url)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        record_details(
            &mut tx,
            id,
            publication.description.as_deref(),
            FeedFormat::StandardSite.label(),
        )
        .await?;
        store_articles(&mut tx, id, documents, now).await?;
        tx.commit().await?;
        self.extract_pending(id).await?;
        Ok(())
    }

    /// The Publication a site advertises at
    /// `/.well-known/site.standard.publication`, as a discovery candidate.
    pub(super) async fn advertised_publication(&self, page_url: &str) -> Option<Candidate> {
        let origin = url::Url::parse(page_url).ok()?;
        let well_known = origin.join("/.well-known/site.standard.publication").ok()?;
        let fetched = self.fetcher.get(well_known.as_str()).await.ok()?;
        let uri = String::from_utf8_lossy(&fetched.body).trim().to_owned();
        AtUri::parse(&uri)?;
        Some(Candidate {
            url: uri,
            title: None,
            format: FeedFormat::StandardSite,
        })
    }
}
