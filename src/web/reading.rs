//! Feeds and Articles in the web UI.

use askama::Template;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use super::{WebState, internal_error, render};
use crate::core::{
    AddFeed, Article, ArticleList, Candidate, Feed, FeedTree, Id, Page, SearchResults,
    SubscribeError,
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
    tree: FeedTree,
    list: ArticleList,
    url: String,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "feed.html")]
struct FeedPage {
    feed: Feed,
    list: ArticleList,
}

#[derive(Template)]
#[template(path = "article.html")]
struct ArticlePage {
    article: Article,
}

#[derive(Template)]
#[template(path = "search.html")]
struct SearchPage {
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
    match state.core.search(&q.q, page).await {
        Ok(results) => render(SearchPage {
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
        Ok(render(FeedPage { feed, list }))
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

pub(super) async fn article(State(state): State<WebState>, Path(id): Path<Id>) -> Response {
    match state.core.article(id).await {
        Ok(Some(article)) => render(ArticlePage { article }),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => internal_error(err),
    }
}

/// Fired by the article page once shown (GET itself never changes state).
pub(super) async fn mark_read(State(state): State<WebState>, Path(id): Path<Id>) -> Response {
    match state.core.mark_read(&[id]).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => internal_error(err),
    }
}
