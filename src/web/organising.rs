//! Folders and Feed settings.

use askama::Template;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use super::reading::PageQuery;
use super::{WebState, internal_error, render};
use crate::core::{ArticleList, Feed, FeedSettings, Folder, FolderError, Id};

#[derive(Template)]
#[template(path = "folders.html")]
struct FoldersPage {
    folders: Vec<Folder>,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "folder.html")]
struct FolderPage {
    from_query: String,
    as_of: chrono::DateTime<chrono::Utc>,
    folder: Folder,
    list: ArticleList,
}

#[derive(Template)]
#[template(path = "feed_settings.html")]
struct FeedSettingsPage {
    feed: Feed,
    folders: Vec<Folder>,
    default_interval: u32,
}

#[derive(Deserialize)]
pub(super) struct NameForm {
    name: String,
}

#[derive(Deserialize)]
pub(super) struct SettingsForm {
    title: String,
    folder: String,
    interval: String,
    /// Present (any value) when the checkbox is ticked.
    extract: Option<String>,
    images: Option<String>,
}

pub(super) async fn folders(State(state): State<WebState>) -> Response {
    folders_page(&state, None).await
}

async fn folders_page(state: &WebState, error: Option<String>) -> Response {
    match state.core.folders().await {
        Ok(folders) => {
            let status = if error.is_some() {
                StatusCode::UNPROCESSABLE_ENTITY
            } else {
                StatusCode::OK
            };
            (status, render(FoldersPage { folders, error })).into_response()
        }
        Err(err) => internal_error(err),
    }
}

pub(super) async fn create_folder(
    State(state): State<WebState>,
    Form(form): Form<NameForm>,
) -> Response {
    folder_result(
        &state,
        state.core.create_folder(&form.name).await.map(|_| ()),
    )
    .await
}

pub(super) async fn rename_folder(
    State(state): State<WebState>,
    Path(id): Path<Id>,
    Form(form): Form<NameForm>,
) -> Response {
    folder_result(&state, state.core.rename_folder(id, &form.name).await).await
}

pub(super) async fn delete_folder(State(state): State<WebState>, Path(id): Path<Id>) -> Response {
    match state.core.delete_folder(id).await {
        Ok(()) => Redirect::to("/folders").into_response(),
        Err(err) => internal_error(err),
    }
}

async fn folder_result(state: &WebState, result: Result<(), FolderError>) -> Response {
    match result {
        Ok(()) => Redirect::to("/folders").into_response(),
        Err(FolderError::Other(err)) => internal_error(err),
        Err(err) => folders_page(state, Some(err.to_string())).await,
    }
}

pub(super) async fn folder(
    State(state): State<WebState>,
    Path(id): Path<Id>,
    Query(q): Query<PageQuery>,
) -> Response {
    let result = async {
        let Some(folder) = state.core.folder(id).await? else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        let list = state.core.folder_unread_articles(id, q.page()).await?;
        Ok(render(FolderPage {
            from_query: crate::core::ListContext::Folder(id).query_string(),
            as_of: state.core.now(),
            folder,
            list,
        }))
    };
    result.await.unwrap_or_else(internal_error)
}

pub(super) async fn feed_settings(State(state): State<WebState>, Path(id): Path<Id>) -> Response {
    let result = async {
        let Some(feed) = state.core.feed(id).await? else {
            return Ok(StatusCode::NOT_FOUND.into_response());
        };
        Ok(render(FeedSettingsPage {
            feed,
            folders: state.core.folders().await?,
            default_interval: state.config.default_poll_interval_minutes,
        }))
    };
    result.await.unwrap_or_else(internal_error)
}

pub(super) async fn save_feed_settings(
    State(state): State<WebState>,
    Path(id): Path<Id>,
    Form(form): Form<SettingsForm>,
) -> Response {
    let settings = FeedSettings {
        title_override: Some(form.title),
        folder_id: form.folder.trim().parse().ok(),
        poll_interval_minutes: form.interval.trim().parse().ok(),
        extract_content: form.extract.is_some(),
        epub_images: form.images.is_some(),
    };
    match state.core.update_feed_settings(id, &settings).await {
        Ok(()) => Redirect::to(&format!("/feeds/{id}")).into_response(),
        Err(err) => internal_error(err),
    }
}

pub(super) async fn unsubscribe(State(state): State<WebState>, Path(id): Path<Id>) -> Response {
    match state.core.unsubscribe(id).await {
        Ok(()) => Redirect::to("/").into_response(),
        Err(err) => internal_error(err),
    }
}
