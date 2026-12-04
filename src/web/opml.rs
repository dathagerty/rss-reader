//! OPML import/export pages.

use askama::Template;
use axum::extract::{Multipart, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::{WebState, internal_error, render};
use crate::core::{ImportError, ImportReport};

#[derive(Template)]
#[template(path = "opml.html")]
struct OpmlPage {
    report: Option<ImportReport>,
    error: Option<String>,
}

pub(super) async fn page() -> Response {
    render(OpmlPage {
        report: None,
        error: None,
    })
}

pub(super) async fn import(State(state): State<WebState>, mut multipart: Multipart) -> Response {
    let mut file = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            file = field.text().await.ok();
        }
    }
    let rejected = |error: String| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            render(OpmlPage {
                report: None,
                error: Some(error),
            }),
        )
            .into_response()
    };
    let Some(xml) = file else {
        return rejected("Choose an OPML file to import.".into());
    };
    match state.core.import_opml(&xml).await {
        Ok(report) => render(OpmlPage {
            report: Some(report),
            error: None,
        }),
        Err(ImportError::Other(err)) => internal_error(err),
        Err(err) => rejected(err.to_string()),
    }
}

pub(super) async fn export(State(state): State<WebState>) -> Response {
    match state.core.export_opml().await {
        Ok(xml) => (
            [
                (header::CONTENT_TYPE, "text/x-opml; charset=utf-8"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"subscriptions.opml\"",
                ),
            ],
            xml,
        )
            .into_response(),
        Err(err) => internal_error(err),
    }
}
