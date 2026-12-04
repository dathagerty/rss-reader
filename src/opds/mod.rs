//! OPDS 1.2 catalog for e-readers (CrossPoint on the Xteink X4, KOReader).
//!
//! Authenticated with HTTP Basic (any username, the owner password). EPUB is
//! the only acquisition format CrossPoint downloads. CrossPoint keeps at most
//! 62 entries per feed, so list pages must stay below that (they use the
//! core's page size of 50). Read Articles are only listed under Starred.

mod atom;

use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::client;
use crate::core::auth::PasswordCheck;
use crate::core::{ArticleList, Core, DigestScope, DigestSummary, FeedSummary, Id, Page};
use crate::epub;
use atom::{Catalog, Entry, Kind, Link};

const REALM: &str = "Basic realm=\"rss-reader\", charset=\"UTF-8\"";

pub fn router(core: Core, trust_forwarded_for: bool) -> Router {
    Router::new()
        .route("/opds", get(root))
        .route("/opds/unread", get(unread))
        .route("/opds/starred", get(starred))
        .route("/opds/folders", get(folders))
        .route("/opds/folders/{folder}", get(folder))
        .route("/opds/feeds/{id}", get(feed))
        .route("/opds/feeds/{id}/cover.jpg", get(cover))
        .route("/opds/search", get(search))
        .route("/opds/search.xml", get(search_description))
        .route("/opds/articles/{id}/{file}", get(download))
        .route("/opds/digests", get(digests))
        .route("/opds/digests/previous", get(previous_digests))
        .route("/opds/digests/new/{scope}/{file}", get(new_digest))
        .route("/opds/digests/{id}", get(digest_page))
        .route("/opds/digests/{id}/mark-read", get(mark_digest_read))
        .route("/opds/digests/{id}/{file}", get(digest_download))
        .route("/opds/mark-read", get(mark_read_list))
        .route("/opds/mark-read/{id}", get(mark_read))
        .layer(middleware::from_fn_with_state(
            (core.clone(), trust_forwarded_for),
            require_basic_auth,
        ))
        .with_state(core)
}

async fn require_basic_auth(
    State((core, trust_forwarded_for)): State<(Core, bool)>,
    headers: HeaderMap,
    req: Request,
    next: Next,
) -> Response {
    let password = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(|b64| {
            base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .ok()
        })
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|creds| creds.split_once(':').map(|(_, pw)| pw.to_owned()));
    let Some(password) = password else {
        return challenge();
    };
    let client = client::key(&headers, req.extensions(), trust_forwarded_for);
    match core.check_password(&client, &password).await {
        Ok(PasswordCheck::Accepted) => next.run(req).await,
        Ok(PasswordCheck::Rejected) => challenge(),
        Ok(PasswordCheck::Throttled { retry_after }) => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, retry_after.num_seconds().to_string())],
            "too many wrong passwords; try again later",
        )
            .into_response(),
        Err(err) => internal_error(err),
    }
}

fn challenge() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, REALM)],
        "authentication required",
    )
        .into_response()
}

#[derive(Deserialize)]
struct PageQuery {
    page: Option<u32>,
}

impl PageQuery {
    fn page(&self) -> Page {
        Page(self.page.unwrap_or(1).max(1))
    }
}

async fn root(State(core): State<Core>) -> Response {
    let now = core.now();
    let mut catalog = Catalog::new(
        "urn:rss-reader:root",
        "RSS Reader",
        Kind::Navigation,
        "/opds",
        now,
    );
    let section = |id: &str, title: &str, text: &str, href: &str, kind: Kind| {
        Entry::new(id, title, now)
            .content(text)
            .link(Link::catalog("subsection", href, kind))
    };
    catalog.entry(section(
        "urn:rss-reader:unread",
        "Unread",
        "Unread Articles from every Feed, newest first.",
        "/opds/unread",
        Kind::Acquisition,
    ));
    catalog.entry(section(
        "urn:rss-reader:starred",
        "Starred",
        "Articles you Starred.",
        "/opds/starred",
        Kind::Acquisition,
    ));
    catalog.entry(section(
        "urn:rss-reader:folders",
        "Folders",
        "Browse by Folder and Feed.",
        "/opds/folders",
        Kind::Navigation,
    ));
    catalog.entry(section(
        "urn:rss-reader:digests",
        "Digests",
        "Bundle many Articles into one book.",
        "/opds/digests",
        Kind::Navigation,
    ));
    catalog.entry(section(
        "urn:rss-reader:mark-read",
        "Mark read",
        "Articles you downloaded; open one to mark it Read.",
        "/opds/mark-read",
        Kind::Navigation,
    ));
    catalog.into_response()
}

async fn unread(State(core): State<Core>, Query(q): Query<PageQuery>) -> Response {
    match core.unread_articles(q.page()).await {
        Ok(list) => article_catalog(
            &core,
            "urn:rss-reader:unread",
            "Unread",
            "/opds/unread",
            list,
        ),
        Err(err) => internal_error(err),
    }
}

async fn starred(State(core): State<Core>, Query(q): Query<PageQuery>) -> Response {
    match core.starred_articles(q.page()).await {
        Ok(list) => article_catalog(
            &core,
            "urn:rss-reader:starred",
            "Starred",
            "/opds/starred",
            list,
        ),
        Err(err) => internal_error(err),
    }
}

async fn folders(State(core): State<Core>) -> Response {
    let tree = match core.feed_tree().await {
        Ok(tree) => tree,
        Err(err) => return internal_error(err),
    };
    let now = core.now();
    let mut catalog = Catalog::new(
        "urn:rss-reader:folders",
        "Folders",
        Kind::Navigation,
        "/opds/folders",
        now,
    );
    for group in &tree.folders {
        catalog.entry(
            Entry::new(
                &format!("urn:rss-reader:folder:{}", group.folder.id),
                &group.folder.name,
                now,
            )
            .content(&format!("{} unread", group.unread))
            .link(Link::catalog(
                "subsection",
                &format!("/opds/folders/{}", group.folder.id),
                Kind::Navigation,
            )),
        );
    }
    if !tree.unfiled.is_empty() {
        let unread: i64 = tree.unfiled.iter().map(|f| f.unread).sum();
        catalog.entry(
            Entry::new("urn:rss-reader:folder:unfiled", "Unfiled", now)
                .content(&format!("{unread} unread"))
                .link(Link::catalog(
                    "subsection",
                    "/opds/folders/unfiled",
                    Kind::Navigation,
                )),
        );
    }
    catalog.into_response()
}

/// The Feeds of one Folder (or the unfiled ones).
async fn folder(State(core): State<Core>, Path(folder): Path<String>) -> Response {
    let tree = match core.feed_tree().await {
        Ok(tree) => tree,
        Err(err) => return internal_error(err),
    };
    let (name, feeds): (String, &[FeedSummary]) = if folder == "unfiled" {
        ("Unfiled".into(), &tree.unfiled)
    } else {
        match tree
            .folders
            .iter()
            .find(|g| g.folder.id.to_string() == folder)
        {
            Some(group) => (group.folder.name.clone(), &group.feeds),
            None => return StatusCode::NOT_FOUND.into_response(),
        }
    };
    let now = core.now();
    let mut catalog = Catalog::new(
        &format!("urn:rss-reader:folder:{folder}"),
        &name,
        Kind::Navigation,
        &format!("/opds/folders/{folder}"),
        now,
    );
    catalog.link(Link::catalog("up", "/opds/folders", Kind::Navigation));
    for feed in feeds {
        catalog.entry(
            Entry::new(
                &format!("urn:rss-reader:feed:{}", feed.id),
                &feed.title,
                now,
            )
            .content(&format!("{} unread", feed.unread))
            .link(Link::catalog(
                "subsection",
                &format!("/opds/feeds/{}", feed.id),
                Kind::Acquisition,
            )),
        );
    }
    catalog.into_response()
}

/// A Feed's unread Articles.
async fn feed(
    State(core): State<Core>,
    Path(id): Path<Id>,
    Query(q): Query<PageQuery>,
) -> Response {
    let result = async {
        let Some(feed) = core.feed(id).await? else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        let list = core.feed_unread_articles(id, q.page()).await?;
        Ok(article_catalog(
            &core,
            &format!("urn:rss-reader:feed:{id}"),
            &feed.title,
            &format!("/opds/feeds/{id}"),
            list,
        ))
    };
    result.await.unwrap_or_else(internal_error)
}

async fn cover(State(core): State<Core>, Path(id): Path<Id>) -> Response {
    match core.feed_cover(id).await {
        Ok(Some(jpeg)) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "private, max-age=86400"),
            ],
            jpeg,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => internal_error(err),
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    page: Option<u32>,
}

/// Search results, limited to what the catalog shows (unread or Starred).
async fn search(State(core): State<Core>, Query(q): Query<SearchQuery>) -> Response {
    let page = Page(q.page.unwrap_or(1).max(1));
    let results = match core.search(&q.q, page, true).await {
        Ok(results) => results,
        Err(err) => return internal_error(err),
    };
    let base = format!("/opds/search?q={}", urlencode(&q.q));
    let mut catalog = Catalog::new(
        "urn:rss-reader:search",
        &format!("Search: {}", q.q),
        Kind::Acquisition,
        &format!("{base}&page={}", page.0),
        core.now(),
    );
    if page.0 > 1 {
        catalog.link(Link::catalog(
            "previous",
            &format!("{base}&page={}", page.0 - 1),
            Kind::Acquisition,
        ));
    }
    if results.has_more {
        catalog.link(Link::catalog(
            "next",
            &format!("{base}&page={}", page.0 + 1),
            Kind::Acquisition,
        ));
    }
    for hit in results.hits {
        catalog.entry(article_entry(&ArticleRef {
            id: hit.id,
            feed_id: hit.feed_id,
            title: &hit.title,
            feed_title: &hit.feed_title,
            sort_at: hit.sort_at,
            feed_has_icon: hit.feed_has_icon,
        }));
    }
    catalog.into_response()
}

async fn search_description() -> Response {
    (
        [(header::CONTENT_TYPE, "application/opensearchdescription+xml")],
        r#"<?xml version="1.0" encoding="UTF-8"?>
<OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/">
  <ShortName>RSS Reader</ShortName>
  <Description>Search unread and Starred Articles</Description>
  <InputEncoding>UTF-8</InputEncoding>
  <OutputEncoding>UTF-8</OutputEncoding>
  <Url type="application/atom+xml;profile=opds-catalog;kind=acquisition" template="/opds/search?q={searchTerms}"/>
</OpenSearchDescription>
"#,
    )
        .into_response()
}

/// Per-Article EPUB. The file segment is cosmetic (CrossPoint names the
/// download after it); the id decides. Downloading never marks Read.
async fn download(State(core): State<Core>, Path((id, _file)): Path<(Id, String)>) -> Response {
    match core.article_epub(id).await {
        Ok(Some(file)) => {
            if let Err(err) = core.record_download(id).await {
                return internal_error(err);
            }
            (
                [
                    (header::CONTENT_TYPE, "application/epub+zip".to_owned()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{}\"", file.file_name),
                    ),
                ],
                file.bytes,
            )
                .into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => internal_error(err),
    }
}

/// Digests: one "New Digest" download per scope (all unread, Starred, each
/// Folder, each Feed) and the list of previous Digests. Downloading a "New
/// Digest" entry creates the snapshot (an OPDS-only GET side effect, like
/// marking Read; ADR 0003).
async fn digests(State(core): State<Core>) -> Response {
    let tree = match core.feed_tree().await {
        Ok(tree) => tree,
        Err(err) => return internal_error(err),
    };
    let now = core.now();
    let mut catalog = Catalog::new(
        "urn:rss-reader:digests",
        "Digests",
        Kind::Navigation,
        "/opds/digests",
        now,
    );
    let mut offer = |scope: DigestScope, label: &str| {
        let href = format!(
            "/opds/digests/new/{}/digest-{}.epub",
            scope.slug(),
            epub::file_stem(label)
        );
        catalog.entry(
            Entry::new(
                &format!("urn:rss-reader:new-digest:{}", scope.slug()),
                &format!("New Digest: {label}"),
                now,
            )
            .content("Download to create a Digest of the newest Articles here.")
            .link(Link::epub(&href)),
        );
    };
    offer(DigestScope::Unread, "All unread");
    offer(DigestScope::Starred, "Starred");
    for group in &tree.folders {
        offer(DigestScope::Folder(group.folder.id), &group.folder.name);
    }
    let mut feeds: Vec<&FeedSummary> = tree
        .folders
        .iter()
        .flat_map(|g| &g.feeds)
        .chain(&tree.unfiled)
        .collect();
    feeds.sort_by_key(|f| f.title.to_lowercase());
    for feed in feeds {
        offer(DigestScope::Feed(feed.id), &feed.title);
    }
    catalog.entry(
        Entry::new("urn:rss-reader:previous-digests", "Previous Digests", now)
            .content("Download a Digest again, or mark all its Articles Read.")
            .link(Link::catalog(
                "subsection",
                "/opds/digests/previous",
                Kind::Navigation,
            )),
    );
    catalog.into_response()
}

async fn previous_digests(State(core): State<Core>) -> Response {
    let digests = match core.digests().await {
        Ok(digests) => digests,
        Err(err) => return internal_error(err),
    };
    let mut catalog = Catalog::new(
        "urn:rss-reader:previous-digests",
        "Previous Digests",
        Kind::Navigation,
        "/opds/digests/previous",
        core.now(),
    );
    catalog.link(Link::catalog("up", "/opds/digests", Kind::Navigation));
    // CrossPoint shows at most 62 entries; older Digests beyond that are
    // still kept but not listed.
    for digest in digests.iter().take(50) {
        catalog.entry(
            Entry::new(
                &format!("urn:rss-reader:digest:{}", digest.id),
                &digest.title(),
                digest.created_at,
            )
            .content(&format!("{} Articles", digest.articles))
            .link(Link::catalog(
                "subsection",
                &format!("/opds/digests/{}", digest.id),
                Kind::Navigation,
            )),
        );
    }
    catalog.into_response()
}

async fn new_digest(
    State(core): State<Core>,
    Path((scope, _file)): Path<(String, String)>,
) -> Response {
    let Some(scope) = DigestScope::parse(&scope) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match core.create_digest(scope).await {
        Ok(Some(id)) => send_digest(&core, id).await,
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => internal_error(err),
    }
}

/// One Digest: download it again, or mark all its Articles Read. Two entries
/// because CrossPoint shows an entry as a download or a link, not both.
async fn digest_page(State(core): State<Core>, Path(id): Path<Id>) -> Response {
    match core.digest(id).await {
        Ok(Some(digest)) => digest_catalog(&core, &digest),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => internal_error(err),
    }
}

async fn mark_digest_read(State(core): State<Core>, Path(id): Path<Id>) -> Response {
    let result = async {
        let Some(digest) = core.digest(id).await? else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        core.mark_digest_read(id).await?;
        Ok(digest_catalog(&core, &digest))
    };
    result.await.unwrap_or_else(internal_error)
}

async fn digest_download(
    State(core): State<Core>,
    Path((id, _file)): Path<(Id, String)>,
) -> Response {
    send_digest(&core, id).await
}

async fn send_digest(core: &Core, id: Id) -> Response {
    match core.digest_epub(id).await {
        Ok(Some(file)) => (
            [
                (header::CONTENT_TYPE, "application/epub+zip".to_owned()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{}\"", file.file_name),
                ),
            ],
            file.bytes,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => internal_error(err),
    }
}

fn digest_catalog(core: &Core, digest: &DigestSummary) -> Response {
    let mut catalog = Catalog::new(
        &format!("urn:rss-reader:digest:{}", digest.id),
        &digest.title(),
        Kind::Navigation,
        &format!("/opds/digests/{}", digest.id),
        core.now(),
    );
    catalog.link(Link::catalog(
        "up",
        "/opds/digests/previous",
        Kind::Navigation,
    ));
    catalog.entry(
        Entry::new(
            &format!("urn:rss-reader:digest:{}:download", digest.id),
            "Download",
            digest.created_at,
        )
        .content(&format!("{} Articles", digest.articles))
        .link(Link::epub(&format!(
            "/opds/digests/{}/{}",
            digest.id,
            digest.file_name()
        ))),
    );
    catalog.entry(
        Entry::new(
            &format!("urn:rss-reader:digest:{}:mark-read", digest.id),
            "Mark all Read",
            core.now(),
        )
        .content("Marks exactly this Digest's Articles Read.")
        .link(Link::catalog(
            "subsection",
            &format!("/opds/digests/{}/mark-read", digest.id),
            Kind::Navigation,
        )),
    );
    catalog.into_response()
}

/// Downloaded, still-unread Articles. Each entry is a navigation link whose
/// GET marks the Article Read (ADR 0003): e-readers can only follow GETs, and
/// CrossPoint shows an entry as either a download or a link, never both.
async fn mark_read_list(State(core): State<Core>, Query(q): Query<PageQuery>) -> Response {
    mark_read_page(&core, q.page()).await
}

async fn mark_read(State(core): State<Core>, Path(id): Path<Id>) -> Response {
    if let Err(err) = core.set_read(&[id], true).await {
        return internal_error(err);
    }
    // Answer with the refreshed list rather than a redirect: one round trip
    // less on a slow device.
    mark_read_page(&core, Page(1)).await
}

async fn mark_read_page(core: &Core, page: Page) -> Response {
    let list = match core.downloaded_unread(page).await {
        Ok(list) => list,
        Err(err) => return internal_error(err),
    };
    let base = "/opds/mark-read";
    let mut catalog = Catalog::new(
        "urn:rss-reader:mark-read",
        "Mark read",
        Kind::Navigation,
        &page_href(base, page.0),
        core.now(),
    );
    paginate(&mut catalog, base, &list, Kind::Navigation);
    for article in list.articles {
        catalog.entry(
            Entry::new(
                &format!("urn:rss-reader:mark-read:{}", article.id),
                &article.title,
                article.sort_at,
            )
            .content(&format!("Mark Read · {}", article.feed_title))
            .link(Link::catalog(
                "subsection",
                &format!("/opds/mark-read/{}", article.id),
                Kind::Navigation,
            )),
        );
    }
    catalog.into_response()
}

/// An acquisition feed of Articles with pagination.
fn article_catalog(core: &Core, id: &str, title: &str, base: &str, list: ArticleList) -> Response {
    let mut catalog = Catalog::new(
        id,
        title,
        Kind::Acquisition,
        &page_href(base, list.page.0),
        core.now(),
    );
    paginate(&mut catalog, base, &list, Kind::Acquisition);
    for a in &list.articles {
        catalog.entry(article_entry(&ArticleRef {
            id: a.id,
            feed_id: a.feed_id,
            title: &a.title,
            feed_title: &a.feed_title,
            sort_at: a.sort_at,
            feed_has_icon: a.feed_has_icon,
        }));
    }
    catalog.into_response()
}

fn paginate(catalog: &mut Catalog, base: &str, list: &ArticleList, kind: Kind) {
    if list.page.0 > 1 {
        catalog.link(Link::catalog(
            "previous",
            &page_href(base, list.page.0 - 1),
            kind,
        ));
    }
    if list.has_more {
        catalog.link(Link::catalog(
            "next",
            &page_href(base, list.page.0 + 1),
            kind,
        ));
    }
}

struct ArticleRef<'a> {
    id: Id,
    feed_id: Id,
    title: &'a str,
    feed_title: &'a str,
    sort_at: DateTime<Utc>,
    feed_has_icon: bool,
}

/// An Article entry: one EPUB acquisition, plus the Feed icon as cover.
fn article_entry(a: &ArticleRef) -> Entry {
    let href = format!(
        "/opds/articles/{}/{}",
        a.id,
        epub::article_file_name(a.title, a.id)
    );
    let mut entry = Entry::new(
        &format!("urn:rss-reader:article:{}", a.id),
        a.title,
        a.sort_at,
    )
    .content(a.feed_title)
    .link(Link::epub(&href));
    if a.feed_has_icon {
        let cover = format!("/opds/feeds/{}/cover.jpg", a.feed_id);
        entry = entry
            .link(Link::image("http://opds-spec.org/image", &cover))
            .link(Link::image("http://opds-spec.org/image/thumbnail", &cover));
    }
    entry
}

fn page_href(base: &str, page: u32) -> String {
    format!("{base}?page={page}")
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn internal_error(err: anyhow::Error) -> Response {
    tracing::error!(error = %err, "OPDS request failed");
    (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
}
