//! Managing MCP agent tokens.

use askama::Template;
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use super::{WebState, internal_error, render};
use crate::core::{AgentToken, Id};

#[derive(Template)]
#[template(path = "agents.html")]
struct AgentsPage {
    tokens: Vec<AgentToken>,
    new_token: Option<String>,
    endpoint: String,
}

#[derive(Deserialize)]
pub(super) struct NewToken {
    name: String,
}

pub(super) async fn page(State(state): State<WebState>, headers: HeaderMap) -> Response {
    agents_page(&state, &headers, None).await
}

pub(super) async fn create(
    State(state): State<WebState>,
    headers: HeaderMap,
    Form(form): Form<NewToken>,
) -> Response {
    match state.core.create_agent_token(&form.name).await {
        Ok(secret) => agents_page(&state, &headers, Some(secret)).await,
        Err(err) => internal_error(err),
    }
}

pub(super) async fn revoke(State(state): State<WebState>, Path(id): Path<Id>) -> Response {
    match state.core.revoke_agent_token(id).await {
        Ok(()) => Redirect::to("/agents").into_response(),
        Err(err) => internal_error(err),
    }
}

async fn agents_page(state: &WebState, headers: &HeaderMap, new_token: Option<String>) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("this-host");
    let scheme = if state.config.secure_cookies {
        "https"
    } else {
        "http"
    };
    match state.core.agent_tokens().await {
        Ok(tokens) => render(AgentsPage {
            tokens,
            new_token,
            endpoint: format!("{scheme}://{host}/mcp"),
        }),
        Err(err) => internal_error(err),
    }
}
