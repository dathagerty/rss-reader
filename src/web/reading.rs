//! Feeds and Articles in the web UI.

use askama::Template;
use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{WebState, internal_error, render};
use crate::core::{
    AddFeed, Article, ArticleList, Candidate, Feed, FeedTree, Id, ListContext, Page, Scope,
    SearchResults, SubscribeError,
};

#[derive(Deserialize)]
pub(super) struct PageQuery {
    page: Option<u32>,
}

impl PageQuery {
    pub(super) fn page(&self) -> Page {
        Page(self.page.unwrap_or(1).max(1))
    }
}

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage {
    /// Query string carrying the list context into Article links.
    from_query: String,
    as_of: chrono::DateTime<chrono::Utc>,
    tree: FeedTree,
    list: ArticleList,
    url: String,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "feed.html")]
struct FeedPage {
    /// Query string carrying the list context into Article links.
    from_query: String,
    as_of: chrono::DateTime<chrono::Utc>,
    feed: Feed,
    list: ArticleList,
}

#[derive(Template)]
#[template(path = "article.html")]
struct ArticlePage {
    article: Article,
    previous: Option<String>,
    next: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ArticleQuery {
    from: Option<String>,
    q: Option<String>,
    /// The Article the owner came from with "next": "previous" goes back
    /// there even if it has since left the list (e.g. Read, in Unread).
    back: Option<Id>,
}

#[derive(Template)]
#[template(path = "search.html")]
struct SearchPage {
    /// Query string carrying the list context into Article links.
    from_query: String,
    query: String,
    results: SearchResults,
}

#[derive(Deserialize)]
pub(super) struct SearchQuery {
    #[serde(default)]
    q: String,
    page: Option<u32>,
}

pub(super) async fn search(
    State(state): State<WebState>,
    Query(q): Query<SearchQuery>,
) -> Response {
    let page = Page(q.page.unwrap_or(1).max(1));
    match state.core.search(&q.q, page, false).await {
        Ok(results) => render(SearchPage {
            from_query: ListContext::Search(q.q.clone()).query_string(),
            query: q.q,
            results,
        }),
        Err(err) => internal_error(err),
    }
}

#[derive(Template)]
#[template(path = "choose_feed.html")]
struct ChooseFeedPage {
    page_url: String,
    candidates: Vec<Candidate>,
}

#[derive(Deserialize)]
pub(super) struct SubscribeForm {
    url: String,
}

pub(super) async fn home(State(state): State<WebState>, Query(q): Query<PageQuery>) -> Response {
    home_page(&state, q.page(), String::new(), None)
        .await
        .unwrap_or_else(internal_error)
}

async fn home_page(
    state: &WebState,
    page: Page,
    url: String,
    error: Option<String>,
) -> anyhow::Result<Response> {
    Ok(render(HomePage {
        from_query: ListContext::Unread.query_string(),
        as_of: state.core.now(),
        tree: state.core.feed_tree().await?,
        list: state.core.unread_articles(page).await?,
        url,
        error,
    }))
}

pub(super) async fn subscribe(
    State(state): State<WebState>,
    Form(form): Form<SubscribeForm>,
) -> Response {
    let url = form.url.trim().to_owned();
    match state.core.add_feed(&url).await {
        Ok(AddFeed::Subscribed(id)) => Redirect::to(&format!("/feeds/{id}")).into_response(),
        Ok(AddFeed::Choose(candidates)) => render(ChooseFeedPage {
            page_url: url,
            candidates,
        }),
        Err(SubscribeError::Other(err)) => internal_error(err),
        Err(err) => match home_page(&state, Page(1), url, Some(err.to_string())).await {
            Ok(page) => (StatusCode::UNPROCESSABLE_ENTITY, page).into_response(),
            Err(err) => internal_error(err),
        },
    }
}

pub(super) async fn feed(
    State(state): State<WebState>,
    Path(id): Path<Id>,
    Query(q): Query<PageQuery>,
) -> Response {
    let result = async {
        let Some(feed) = state.core.feed(id).await? else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        let list = state.core.feed_articles(id, q.page()).await?;
        Ok(render(FeedPage {
            from_query: ListContext::Feed(id).query_string(),
            as_of: state.core.now(),
            feed,
            list,
        }))
    };
    result.await.unwrap_or_else(internal_error)
}

/// "Refresh now": fetch immediately; any error shows on the Feed page.
pub(super) async fn refresh(State(state): State<WebState>, Path(id): Path<Id>) -> Response {
    match state.core.refresh_feed(id).await {
        Err(SubscribeError::Other(err)) => internal_error(err),
        _ => Redirect::to(&format!("/feeds/{id}")).into_response(),
    }
}

pub(super) async fn article(
    State(state): State<WebState>,
    Path(id): Path<Id>,
    Query(q): Query<ArticleQuery>,
) -> Response {
    let result = async {
        let Some(article) = state.core.article(id).await? else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        let context = ListContext::parse(q.from.as_deref(), q.q.as_deref());
        let (previous, next) = state.core.neighbours(id, &context).await?;
        let previous = q.back.or(previous);
        let link = |to: Id| format!("/articles/{to}{}", context.query_string());
        Ok(render(ArticlePage {
            article,
            previous: previous.map(link),
            next: next.map(|to| format!("{}&back={id}", link(to))),
        }))
    };
    result.await.unwrap_or_else(internal_error)
}

/// Read/Starred toggles. htmx/script requests get 204; plain form posts go
/// back to where they came from (a local path), else the Article.
pub(super) async fn set_state(
    State(state): State<WebState>,
    Path((id, action)): Path<(Id, String)>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let core = &state.core;
    let result = match action.as_str() {
        "read" => core.set_read(&[id], true).await,
        "unread" => core.set_read(&[id], false).await,
        "star" => core.set_starred(&[id], true).await,
        "unstar" => core.set_starred(&[id], false).await,
        "re-extract" => core.re_extract(id).await,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    if let Err(err) = result {
        return internal_error(err);
    }
    if headers.contains_key("hx-request") {
        return StatusCode::NO_CONTENT.into_response();
    }
    // The body is optional (script requests send none), so parse it by hand.
    let back = url::form_urlencoded::parse(&body)
        .find(|(k, _)| k == "back")
        .map(|(_, v)| v.into_owned());
    Redirect::to(&local_path(back).unwrap_or_else(|| format!("/articles/{id}"))).into_response()
}

#[derive(Deserialize)]
pub(super) struct MarkAllForm {
    scope: String,
    id: Option<Id>,
    as_of: DateTime<Utc>,
}

pub(super) async fn mark_all_read(
    State(state): State<WebState>,
    Form(form): Form<MarkAllForm>,
) -> Response {
    let (scope, back) = match (form.scope.as_str(), form.id) {
        ("unread", _) => (Scope::Unread, "/".to_owned()),
        ("feed", Some(id)) => (Scope::Feed(id), format!("/feeds/{id}")),
        ("folder", Some(id)) => (Scope::Folder(id), format!("/folders/{id}")),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    match state.core.mark_all_read(scope, form.as_of).await {
        Ok(()) => Redirect::to(&back).into_response(),
        Err(err) => internal_error(err),
    }
}

#[derive(Template)]
#[template(path = "starred.html")]
struct StarredPage {
    /// Query string carrying the list context into Article links.
    from_query: String,
    list: ArticleList,
}

pub(super) async fn starred(State(state): State<WebState>, Query(q): Query<PageQuery>) -> Response {
    match state.core.starred_articles(q.page()).await {
        Ok(list) => render(StarredPage {
            from_query: ListContext::Starred.query_string(),
            list,
        }),
        Err(err) => internal_error(err),
    }
}

/// Only same-site absolute paths are acceptable redirect targets.
fn local_path(path: Option<String>) -> Option<String> {
    path.filter(|p| p.starts_with('/') && !p.starts_with("//") && !p.contains('\\'))
}
