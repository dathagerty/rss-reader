//! Server-rendered web UI.

mod agents;
mod auth;
mod csrf;
mod opml;
mod organising;
mod reading;

use std::sync::Arc;

use askama::Template;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};

use crate::config::Config;
use crate::core::Core;

#[derive(Clone)]
struct WebState {
    core: Core,
    config: Arc<Config>,
}

pub fn router(core: Core, config: Arc<Config>) -> Router {
    let state = WebState { core, config };
    let authenticated = Router::new()
        .route("/", get(reading::home))
        .route("/feeds", post(reading::subscribe))
        .route("/search", get(reading::search))
        .route("/feeds/{id}", get(reading::feed))
        .route("/feeds/{id}/refresh", post(reading::refresh))
        .route(
            "/feeds/{id}/settings",
            get(organising::feed_settings).post(organising::save_feed_settings),
        )
        .route("/feeds/{id}/unsubscribe", post(organising::unsubscribe))
        .route(
            "/folders",
            get(organising::folders).post(organising::create_folder),
        )
        .route("/folders/{id}", get(organising::folder))
        .route("/opml", get(opml::page))
        .route("/opml/import", post(opml::import))
        .route("/opml/export", get(opml::export))
        .route("/folders/{id}/rename", post(organising::rename_folder))
        .route("/folders/{id}/delete", post(organising::delete_folder))
        .route("/articles/{id}", get(reading::article))
        .route("/articles/{id}/{action}", post(reading::set_state))
        .route("/mark-all-read", post(reading::mark_all_read))
        .route("/starred", get(reading::starred))
        .route("/agents", get(agents::page).post(agents::create))
        .route("/agents/{id}/revoke", post(agents::revoke))
        .route("/logout", post(auth::log_out))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ));
    Router::new()
        .route("/setup", get(auth::setup_page).post(auth::set_password))
        .route("/login", get(auth::login_page).post(auth::log_in))
        .route("/static/htmx.min.js", get(htmx))
        .route("/static/app.js", get(app_js))
        .merge(authenticated)
        .layer(middleware::from_fn_with_state(state.clone(), require_setup))
        .layer(middleware::from_fn(csrf::reject_cross_origin))
        .with_state(state)
}

/// Until a password exists, every page leads to first-run setup.
async fn require_setup(State(state): State<WebState>, req: Request, next: Next) -> Response {
    match state.core.password_is_set().await {
        Ok(true) => next.run(req).await,
        Ok(false) if req.uri().path() == "/setup" => next.run(req).await,
        Ok(false) => Redirect::to("/setup").into_response(),
        Err(err) => internal_error(err),
    }
}

async fn htmx() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        include_str!("../../static/htmx.min.js"),
    )
        .into_response()
}

async fn app_js() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        include_str!("../../static/app.js"),
    )
        .into_response()
}

fn render(page: impl Template) -> Response {
    match page.render() {
        Ok(html) => Html(html).into_response(),
        Err(err) => internal_error(err.into()),
    }
}

fn internal_error(err: anyhow::Error) -> Response {
    tracing::error!(error = %err, "request failed");
    (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
}
