//! Password guessing is throttled per client, on the web login and OPDS.

mod common;

use chrono::Duration;
use common::TestApp;

const PASSWORD: &str = "correct horse battery";

async fn login_from(
    app: &TestApp,
    password: &str,
    forwarded_for: Option<&str>,
) -> reqwest::Response {
    let mut req = TestApp::new_client()
        .post(app.url("/login"))
        .header("Sec-Fetch-Site", "same-origin")
        .form(&[("password", password)]);
    if let Some(ip) = forwarded_for {
        req = req.header("X-Forwarded-For", format!("198.51.100.7, {ip}"));
    }
    req.send().await.unwrap()
}

async fn login(app: &TestApp, password: &str) -> reqwest::Response {
    login_from(app, password, None).await
}

async fn fail_logins(app: &TestApp, n: usize) {
    for _ in 0..n {
        assert_eq!(login(app, "wrong guess").await.status(), 401);
    }
}

#[tokio::test]
async fn after_five_failures_even_the_right_password_is_refused_for_a_while() {
    let app = TestApp::spawn_logged_in().await;
    fail_logins(&app, 5).await;

    let throttled = login(&app, PASSWORD).await;

    assert_eq!(throttled.status(), 429);
    let retry: i64 = throttled.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=15 * 60).contains(&retry), "{retry}");

    app.clock.advance(Duration::minutes(15));
    assert_eq!(login(&app, PASSWORD).await.status(), 303);
}

#[tokio::test]
async fn opds_basic_auth_is_throttled_too() {
    let app = TestApp::spawn_logged_in().await;
    for _ in 0..5 {
        assert_eq!(
            app.opds_raw("/opds", Some("wrong guess")).await.status(),
            401
        );
    }

    let throttled = app.opds_raw("/opds", Some(PASSWORD)).await;

    assert_eq!(throttled.status(), 429);
    assert!(throttled.headers().contains_key("retry-after"));
}

#[tokio::test]
async fn web_and_opds_failures_count_together() {
    let app = TestApp::spawn_logged_in().await;
    fail_logins(&app, 3).await;
    for _ in 0..2 {
        app.opds_raw("/opds", Some("wrong guess")).await;
    }

    assert_eq!(app.opds_raw("/opds", Some(PASSWORD)).await.status(), 429);
    assert_eq!(login(&app, PASSWORD).await.status(), 429);
}

#[tokio::test]
async fn a_successful_login_clears_earlier_failures() {
    let app = TestApp::spawn_logged_in().await;
    fail_logins(&app, 4).await;
    assert_eq!(login(&app, PASSWORD).await.status(), 303);

    fail_logins(&app, 4).await;

    assert_eq!(login(&app, PASSWORD).await.status(), 303);
}

#[tokio::test]
async fn failures_age_out_of_the_window() {
    let app = TestApp::spawn_logged_in().await;
    fail_logins(&app, 4).await;
    app.clock.advance(Duration::minutes(16));

    fail_logins(&app, 4).await;

    assert_eq!(login(&app, PASSWORD).await.status(), 303);
}

#[tokio::test]
async fn existing_sessions_keep_working_during_a_lockout() {
    let app = TestApp::spawn_logged_in().await;
    fail_logins(&app, 5).await;
    assert_eq!(login(&app, "wrong guess").await.status(), 429);

    assert_eq!(app.get("/").await.status(), 200);
}

#[tokio::test]
async fn behind_a_trusted_proxy_clients_are_told_apart_by_forwarded_for() {
    let app = TestApp::spawn_with(|c| c.trust_forwarded_for = true).await;
    app.set_password(PASSWORD).await;
    for _ in 0..5 {
        assert_eq!(
            login_from(&app, "wrong guess", Some("203.0.113.1"))
                .await
                .status(),
            401
        );
    }

    assert_eq!(
        login_from(&app, PASSWORD, Some("203.0.113.1"))
            .await
            .status(),
        429
    );
    assert_eq!(
        login_from(&app, PASSWORD, Some("203.0.113.2"))
            .await
            .status(),
        303
    );
}

#[tokio::test]
async fn forwarded_for_is_ignored_unless_trusted() {
    let app = TestApp::spawn_logged_in().await;
    for _ in 0..5 {
        login_from(&app, "wrong guess", Some("203.0.113.1")).await;
    }

    assert_eq!(
        login_from(&app, PASSWORD, Some("203.0.113.2"))
            .await
            .status(),
        429
    );
}

#[tokio::test]
async fn parallel_guesses_cannot_exceed_the_limit() {
    let app = TestApp::spawn_logged_in().await;

    let attempts = (0..12).map(|_| async { login(&app, "wrong guess").await.status().as_u16() });
    let statuses = futures::future::join_all(attempts).await;

    assert_eq!(
        statuses.iter().filter(|s| **s == 401).count(),
        5,
        "{statuses:?}"
    );
    assert_eq!(login(&app, PASSWORD).await.status(), 429);
}
