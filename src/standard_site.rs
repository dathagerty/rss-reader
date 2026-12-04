//! standard.site Publications and Documents on the AT Protocol: identity
//! resolution, record fetching (plain XRPC over HTTP), and mapping
//! Documents to Articles.

use chrono::{DateTime, Utc};
use serde_json::Value;
use url::Url;

use crate::fetch::Fetcher;
use crate::parse::ParsedArticle;
use crate::sanitize;

pub const PUBLICATION: &str = "site.standard.publication";
pub const DOCUMENT: &str = "site.standard.document";
/// Stop after this many listRecords pages (100 records each).
const MAX_PAGES: usize = 50;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct AtError(pub String);

fn err(msg: impl Into<String>) -> AtError {
    AtError(msg.into())
}

/// An `at://authority/collection/rkey` URI.
#[derive(Debug, Clone)]
pub struct AtUri {
    pub authority: String,
    pub collection: String,
    pub rkey: String,
}

impl AtUri {
    pub fn parse(s: &str) -> Option<AtUri> {
        let rest = s.trim().strip_prefix("at://")?;
        let mut parts = rest.split('/');
        let (authority, collection, rkey) = (parts.next()?, parts.next()?, parts.next()?);
        (parts.next().is_none() && !authority.is_empty() && !rkey.is_empty()).then(|| AtUri {
            authority: authority.to_owned(),
            collection: collection.to_owned(),
            rkey: rkey.to_owned(),
        })
    }
}

/// A Publication as stored for a Feed.
#[derive(Debug, Clone)]
pub struct Publication {
    pub uri: String,
    pub did: String,
    pub pds: String,
    pub name: String,
    pub description: Option<String>,
    pub url: Option<String>,
    pub icon_url: Option<String>,
}

#[derive(Clone)]
pub struct AtClient {
    fetcher: Fetcher,
    plc_directory: String,
    handle_resolver: String,
}

impl AtClient {
    pub fn new(fetcher: Fetcher, plc_directory: &str, handle_resolver: &str) -> AtClient {
        AtClient {
            fetcher,
            plc_directory: plc_directory.trim_end_matches('/').to_owned(),
            handle_resolver: handle_resolver.trim_end_matches('/').to_owned(),
        }
    }

    /// Fetch a Publication record by its at:// URI.
    pub async fn publication(&self, uri: &str) -> Result<Publication, AtError> {
        let at =
            AtUri::parse(uri).ok_or_else(|| err(format!("{uri} is not an at:// record URI")))?;
        if at.collection != PUBLICATION {
            return Err(err(format!("{uri} is not a standard.site Publication")));
        }
        let did = self.did_for(&at.authority).await?;
        let pds = self.pds_for(&did).await?;
        let record = self.get_record(&pds, &did, PUBLICATION, &at.rkey).await?;
        Ok(publication_from(
            &format!("at://{did}/{PUBLICATION}/{}", at.rkey),
            &did,
            &pds,
            &record,
        ))
    }

    /// Every Publication in the repository of a handle or DID.
    pub async fn publications_of(&self, actor: &str) -> Result<Vec<Publication>, AtError> {
        let did = self.did_for(actor.trim_start_matches('@')).await?;
        let pds = self.pds_for(&did).await?;
        let (records, _) = self.list_records(&pds, &did, PUBLICATION, None).await?;
        Ok(records
            .iter()
            .filter_map(|r| {
                Some(publication_from(
                    r.get("uri")?.as_str()?,
                    &did,
                    &pds,
                    r.get("value")?,
                ))
            })
            .collect())
    }

    /// All Documents of `publication`, mapped to Articles.
    pub async fn documents(
        &self,
        publication: &Publication,
    ) -> Result<Vec<ParsedArticle>, AtError> {
        let mut articles = Vec::new();
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let (records, next) = self
                .list_records(
                    &publication.pds,
                    &publication.did,
                    DOCUMENT,
                    cursor.as_deref(),
                )
                .await?;
            articles.extend(records.iter().filter_map(|r| document(publication, r)));
            match next {
                Some(next) if !records.is_empty() => cursor = Some(next),
                _ => break,
            }
        }
        Ok(articles)
    }

    async fn did_for(&self, actor: &str) -> Result<String, AtError> {
        if actor.starts_with("did:") {
            return Ok(actor.to_owned());
        }
        let mut url = self.xrpc(&self.handle_resolver, "com.atproto.identity.resolveHandle")?;
        url.query_pairs_mut().append_pair("handle", actor);
        let body = self.get_json(url.as_str()).await?;
        body.get("did")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| err(format!("could not resolve the handle {actor}")))
    }

    async fn pds_for(&self, did: &str) -> Result<String, AtError> {
        let doc_url = if let Some(host) = did.strip_prefix("did:web:") {
            format!("https://{}/.well-known/did.json", host.replace("%3A", ":"))
        } else if did.starts_with("did:plc:") {
            format!("{}/{did}", self.plc_directory)
        } else {
            return Err(err(format!("unsupported DID method: {did}")));
        };
        let doc = self.get_json(&doc_url).await?;
        doc.get("service")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|s| {
                s.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.ends_with("#atproto_pds"))
            })
            .and_then(|s| s.get("serviceEndpoint")?.as_str())
            .map(|s| s.trim_end_matches('/').to_owned())
            .ok_or_else(|| err(format!("no PDS listed for {did}")))
    }

    async fn get_record(
        &self,
        pds: &str,
        did: &str,
        collection: &str,
        rkey: &str,
    ) -> Result<Value, AtError> {
        let mut url = self.xrpc(pds, "com.atproto.repo.getRecord")?;
        url.query_pairs_mut()
            .append_pair("repo", did)
            .append_pair("collection", collection)
            .append_pair("rkey", rkey);
        let body = self.get_json(url.as_str()).await?;
        body.get("value")
            .cloned()
            .ok_or_else(|| err("record has no value"))
    }

    async fn list_records(
        &self,
        pds: &str,
        did: &str,
        collection: &str,
        cursor: Option<&str>,
    ) -> Result<(Vec<Value>, Option<String>), AtError> {
        let mut url = self.xrpc(pds, "com.atproto.repo.listRecords")?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("repo", did)
                .append_pair("collection", collection)
                .append_pair("limit", "100");
            if let Some(cursor) = cursor {
                q.append_pair("cursor", cursor);
            }
        }
        let body = self.get_json(url.as_str()).await?;
        let records = body
            .get("records")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let cursor = body
            .get("cursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok((records, cursor))
    }

    fn xrpc(&self, base: &str, method: &str) -> Result<Url, AtError> {
        Url::parse(&format!("{base}/xrpc/{method}"))
            .map_err(|e| err(format!("bad service URL {base}: {e}")))
    }

    async fn get_json(&self, url: &str) -> Result<Value, AtError> {
        let fetched = self
            .fetcher
            .get(url)
            .await
            .map_err(|e| err(e.to_string()))?;
        serde_json::from_slice(&fetched.body)
            .map_err(|e| err(format!("{url} returned invalid JSON: {e}")))
    }
}

fn publication_from(uri: &str, did: &str, pds: &str, record: &Value) -> Publication {
    let text = |key: &str| {
        record
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let icon_url = record
        .get("icon")
        .and_then(|icon| icon.get("ref")?.get("$link")?.as_str())
        .map(|cid| {
            let mut url =
                Url::parse(&format!("{pds}/xrpc/com.atproto.sync.getBlob")).expect("PDS URL");
            url.query_pairs_mut()
                .append_pair("did", did)
                .append_pair("cid", cid);
            url.to_string()
        });
    Publication {
        uri: uri.to_owned(),
        did: did.to_owned(),
        pds: pds.to_owned(),
        name: text("name").unwrap_or("Untitled Publication").to_owned(),
        description: text("description").map(str::to_owned),
        url: text("url").map(str::to_owned),
        icon_url,
    }
}

/// A Document record of `publication` as an Article; `None` for records
/// belonging to another Publication or missing required fields.
fn document(publication: &Publication, record: &Value) -> Option<ParsedArticle> {
    let uri = record.get("uri")?.as_str()?;
    let value = record.get("value")?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let site = text("site")?.trim_end_matches('/');
    let belongs = site == publication.uri
        || publication
            .url
            .as_deref()
            .is_some_and(|u| u.trim_end_matches('/') == site);
    if !belongs {
        return None;
    }
    let date = |key: &str| {
        text(key)
            .and_then(|d| DateTime::parse_from_rfc3339(d).ok())
            .map(|d| d.with_timezone(&Utc))
    };
    let link = match (publication.url.as_deref(), text("path")) {
        (Some(base), Some(path)) => Some(canonical_url(base, path)),
        _ => None,
    };
    let content = text("textContent")
        .or_else(|| text("description"))
        .map(sanitize::text_to_html)
        .unwrap_or_default();
    Some(ParsedArticle {
        identity_key: format!("at:{uri}"),
        link,
        title: text("title").unwrap_or("Untitled").to_owned(),
        author: None,
        published_at: date("publishedAt"),
        updated_at: date("updatedAt"),
        content,
    })
}

/// Publication URL joined with a Document path, with exactly one slash.
pub fn canonical_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}
