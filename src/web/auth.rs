//! First-run setup, login, logout, and the session gate.

use askama::Template;
use axum::extract::{Form, Request, State};
use axum::http::{Extensions, HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use serde::Deserialize;

use super::{WebState, internal_error, render};
use crate::client;
use crate::core::auth::{LogIn, SessionToken, SetupError, session_lifetime};

const SESSION_COOKIE: &str = "session";

#[derive(Template)]
#[template(path = "setup.html")]
struct SetupPage {
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct SetupForm {
    password: String,
    confirm: String,
}

#[derive(Deserialize)]
pub(super) struct LoginForm {
    password: String,
}

pub(super) async fn setup_page(State(state): State<WebState>) -> Response {
    match state.core.password_is_set().await {
        Ok(true) => Redirect::to("/login").into_response(),
        Ok(false) => render(SetupPage { error: None }),
        Err(err) => internal_error(err),
    }
}

pub(super) async fn set_password(
    State(state): State<WebState>,
    jar: CookieJar,
    Form(form): Form<SetupForm>,
) -> Response {
    let retry = |error: String| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            render(SetupPage { error: Some(error) }),
        )
            .into_response()
    };
    if form.password != form.confirm {
        return retry("The passwords don't match.".into());
    }
    match state.core.set_initial_password(&form.password).await {
        Ok(token) => logged_in(&state, jar, token),
        Err(SetupError::AlreadySet) => Redirect::to("/login").into_response(),
        Err(err @ SetupError::TooShort) => retry(err.to_string()),
        Err(SetupError::Other(err)) => internal_error(err),
    }
}

pub(super) async fn login_page() -> Response {
    render(LoginPage { error: None })
}

pub(super) async fn log_in(
    State(state): State<WebState>,
    headers: HeaderMap,
    extensions: Extensions,
    jar: CookieJar,
    Form(form): Form<LoginForm>,
) -> Response {
    let client = client::key(&headers, &extensions, state.config.trust_forwarded_for);
    match state.core.log_in(&client, &form.password).await {
        Ok(LogIn::Session(token)) => logged_in(&state, jar, token),
        Ok(LogIn::Rejected) => (
            StatusCode::UNAUTHORIZED,
            render(LoginPage {
                error: Some("Wrong password.".into()),
            }),
        )
            .into_response(),
        Ok(LogIn::Throttled { retry_after }) => {
            let minutes = (retry_after.num_seconds() + 59) / 60;
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, retry_after.num_seconds().to_string())],
                render(LoginPage {
                    error: Some(format!(
                        "Too many wrong passwords. Try again in {minutes} minute{}.",
                        if minutes == 1 { "" } else { "s" }
                    )),
                }),
            )
                .into_response()
        }
        Err(err) => internal_error(err),
    }
}

pub(super) async fn log_out(State(state): State<WebState>, jar: CookieJar) -> Response {
    if let Some(cookie) = jar.get(SESSION_COOKIE)
        && let Err(err) = state.core.log_out(cookie.value()).await
    {
        return internal_error(err);
    }
    let jar = jar.remove(Cookie::build(SESSION_COOKIE).path("/"));
    (jar, Redirect::to("/login")).into_response()
}

/// Pages behind this layer need a valid session; otherwise go to login.
pub(super) async fn require_session(
    State(state): State<WebState>,
    jar: CookieJar,
    req: Request,
    next: Next,
) -> Response {
    let Some(cookie) = jar.get(SESSION_COOKIE) else {
        return Redirect::to("/login").into_response();
    };
    match state.core.session_is_valid(cookie.value()).await {
        Ok(true) => next.run(req).await,
        Ok(false) => Redirect::to("/login").into_response(),
        Err(err) => internal_error(err),
    }
}

fn logged_in(state: &WebState, jar: CookieJar, token: SessionToken) -> Response {
    let cookie = Cookie::build((SESSION_COOKIE, token.0))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(state.config.secure_cookies)
        .max_age(time_duration(session_lifetime()));
    (jar.add(cookie), Redirect::to("/")).into_response()
}

fn time_duration(d: chrono::Duration) -> time::Duration {
    time::Duration::seconds(d.num_seconds())
}
