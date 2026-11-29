//! OPDS 1.2 catalog for e-readers (CrossPoint on the Xteink X4, KOReader).
//!
//! Authenticated with HTTP Basic (any username, the owner password). EPUB is
//! the only acquisition format CrossPoint downloads. CrossPoint keeps at most
//! 62 entries per feed, so list pages must stay below that (they use the
//! core's page size of 50).

mod atom;

use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use serde::Deserialize;

use crate::core::{Core, Id, Page};
use crate::epub;
use atom::{Catalog, Entry, Kind, Link};

const REALM: &str = "Basic realm=\"rss-reader\", charset=\"UTF-8\"";

pub fn router(core: Core) -> Router {
    Router::new()
        .route("/opds", get(root))
        .route("/opds/unread", get(unread))
        .route("/opds/articles/{id}/{file}", get(download))
        .route("/opds/mark-read", get(mark_read_list))
        .route("/opds/mark-read/{id}", get(mark_read))
        .layer(middleware::from_fn_with_state(
            core.clone(),
            require_basic_auth,
        ))
        .with_state(core)
}

async fn require_basic_auth(
    State(core): State<Core>,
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
    match password {
        Some(pw) => match core.password_matches(&pw).await {
            Ok(true) => next.run(req).await,
            Ok(false) => challenge(),
            Err(err) => internal_error(err),
        },
        None => challenge(),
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

async fn root(State(core): State<Core>) -> Response {
    let mut catalog = Catalog::new(
        "urn:rss-reader:root",
        "RSS Reader",
        Kind::Navigation,
        "/opds",
        core.now(),
    );
    catalog.entry(
        Entry::new("urn:rss-reader:unread", "Unread", core.now())
            .content("Unread Articles from every Feed, newest first.")
            .link(Link::catalog(
                "subsection",
                "/opds/unread",
                Kind::Acquisition,
            )),
    );
    catalog.entry(
        Entry::new("urn:rss-reader:mark-read", "Mark read", core.now())
            .content("Articles you downloaded; open one to mark it Read.")
            .link(Link::catalog(
                "subsection",
                "/opds/mark-read",
                Kind::Navigation,
            )),
    );
    catalog.into_response()
}

async fn unread(State(core): State<Core>, Query(q): Query<PageQuery>) -> Response {
    let page = Page(q.page.unwrap_or(1).max(1));
    let list = match core.unread_articles(page).await {
        Ok(list) => list,
        Err(err) => return internal_error(err),
    };
    let mut catalog = Catalog::new(
        "urn:rss-reader:unread",
        "Unread",
        Kind::Acquisition,
        &page_href("/opds/unread", page.0),
        core.now(),
    );
    if page.0 > 1 {
        catalog.link(Link::catalog(
            "previous",
            &page_href("/opds/unread", page.0 - 1),
            Kind::Acquisition,
        ));
    }
    if list.has_more {
        catalog.link(Link::catalog(
            "next",
            &page_href("/opds/unread", page.0 + 1),
            Kind::Acquisition,
        ));
    }
    for article in list.articles {
        let href = format!(
            "/opds/articles/{}/{}.epub",
            article.id,
            epub::file_stem(&article.title)
        );
        catalog.entry(
            Entry::new(
                &format!("urn:rss-reader:article:{}", article.id),
                &article.title,
                article.sort_at,
            )
            .content(&article.feed_title)
            .link(Link::epub(&href)),
        );
    }
    catalog.into_response()
}

/// Downloaded, still-unread Articles. Each entry is a navigation link whose
/// GET marks the Article Read (ADR 0003): e-readers can only follow GETs, and
/// CrossPoint shows an entry as either a download or a link, never both.
async fn mark_read_list(State(core): State<Core>, Query(q): Query<PageQuery>) -> Response {
    mark_read_page(&core, Page(q.page.unwrap_or(1).max(1))).await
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
    if page.0 > 1 {
        catalog.link(Link::catalog(
            "previous",
            &page_href(base, page.0 - 1),
            Kind::Navigation,
        ));
    }
    if list.has_more {
        catalog.link(Link::catalog(
            "next",
            &page_href(base, page.0 + 1),
            Kind::Navigation,
        ));
    }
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

fn page_href(base: &str, page: u32) -> String {
    format!("{base}?page={page}")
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

fn internal_error(err: anyhow::Error) -> Response {
    tracing::error!(error = %err, "OPDS request failed");
    (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
}
