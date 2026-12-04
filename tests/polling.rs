//! Feeds refresh on a schedule, politely, and survive failures.

mod common;

use chrono::Duration;
use common::{TestApp, location};
use wiremock::ResponseTemplate;

const RSS: &str = "application/rss+xml";

fn rss(titles: &[&str]) -> String {
    let items: String = titles
        .iter()
        .map(|t| format!("<item><guid>{t}</guid><title>{t}</title></item>"))
        .collect();
    format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Polled</title>{items}</channel></rss>"#
    )
}

async fn subscribed(app: &TestApp, titles: &[&str]) -> String {
    app.serve("/feed.xml", RSS, rss(titles)).await;
    let res = app.subscribe(&app.upstream_url("/feed.xml")).await;
    location(&res).to_owned()
}

fn minutes(n: i64) -> Duration {
    Duration::minutes(n)
}

#[tokio::test]
async fn feeds_are_refetched_once_their_interval_elapses() {
    let app = TestApp::spawn_logged_in().await;
    subscribed(&app, &["Old"]).await;
    app.serve("/feed.xml", RSS, rss(&["Old", "New"])).await;

    app.advance(minutes(29)).await;
    assert_eq!(app.page("/").await.texts(".article .title"), ["Old"]);

    app.advance(minutes(2)).await;
    let mut titles = app.page("/").await.texts(".article .title");
    titles.sort();
    assert_eq!(titles, ["New", "Old"]);
}

#[tokio::test]
async fn refetches_send_the_stored_validators() {
    let app = TestApp::spawn_logged_in().await;
    app.serve_response(
        "/feed.xml",
        ResponseTemplate::new(200)
            .insert_header("content-type", RSS)
            .insert_header("etag", "\"v1\"")
            .insert_header("last-modified", "Mon, 05 Jan 2026 10:00:00 GMT")
            .set_body_string(rss(&["Old"])),
    )
    .await;
    app.subscribe(&app.upstream_url("/feed.xml")).await;

    app.advance(minutes(31)).await;

    let requests = app.upstream_requests("/feed.xml").await;
    let poll = requests.last().unwrap();
    assert_eq!(poll.headers["if-none-match"], "\"v1\"");
    assert_eq!(
        poll.headers["if-modified-since"],
        "Mon, 05 Jan 2026 10:00:00 GMT"
    );
}

#[tokio::test]
async fn not_modified_keeps_articles_and_counts_as_success() {
    let app = TestApp::spawn_logged_in().await;
    let feed = subscribed(&app, &["Kept"]).await;
    app.serve_response("/feed.xml", ResponseTemplate::new(304))
        .await;

    for _ in 0..4 {
        app.advance(minutes(31)).await;
    }

    assert_eq!(app.page("/").await.texts(".article .title"), ["Kept"]);
    assert!(app.page(&feed).await.texts(".feed-error").is_empty());
    assert_eq!(
        app.upstream_requests("/feed.xml").await.len(),
        4,
        "polled on schedule"
    );
}

#[tokio::test]
async fn failures_back_off_exponentially() {
    let app = TestApp::spawn_logged_in().await;
    subscribed(&app, &["A"]).await;
    app.serve_response("/feed.xml", ResponseTemplate::new(500))
        .await;

    app.advance(minutes(31)).await; // 1st failure at t=31; next try 60 min later
    app.advance(minutes(59)).await;
    assert_eq!(app.upstream_requests("/feed.xml").await.len(), 1);
    app.advance(minutes(2)).await; // 2nd failure at t=92; next try 120 min later
    assert_eq!(app.upstream_requests("/feed.xml").await.len(), 2);

    app.advance(minutes(119)).await;
    assert_eq!(app.upstream_requests("/feed.xml").await.len(), 2);
    app.advance(minutes(2)).await;
    assert_eq!(app.upstream_requests("/feed.xml").await.len(), 3);
}

#[tokio::test]
async fn backoff_is_capped_at_a_day() {
    let app = TestApp::spawn_logged_in().await;
    subscribed(&app, &["A"]).await;
    app.serve_response("/feed.xml", ResponseTemplate::new(500))
        .await;

    // Enough failures that an uncapped delay would exceed a day.
    for _ in 0..20 {
        app.advance(Duration::hours(25)).await;
    }

    assert_eq!(app.upstream_requests("/feed.xml").await.len(), 20);
}

#[tokio::test]
async fn a_success_resets_the_backoff() {
    let app = TestApp::spawn_logged_in().await;
    subscribed(&app, &["A"]).await;
    app.serve_response("/feed.xml", ResponseTemplate::new(500))
        .await;
    app.advance(minutes(31)).await; // fail; retry in 60
    app.advance(minutes(61)).await; // fail; retry in 120
    app.serve("/feed.xml", RSS, rss(&["A"])).await;
    app.advance(minutes(121)).await; // succeeds (request 1 since the reset)

    app.advance(minutes(31)).await;

    assert_eq!(
        app.upstream_requests("/feed.xml").await.len(),
        2,
        "back on the 30-minute interval"
    );
}

#[tokio::test]
async fn persistently_failing_feeds_are_flagged_with_the_error_and_kept() {
    let app = TestApp::spawn_logged_in().await;
    let feed = subscribed(&app, &["Still here"]).await;
    app.serve_response("/feed.xml", ResponseTemplate::new(503))
        .await;

    for _ in 0..3 {
        app.advance(Duration::hours(25)).await;
    }

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed.failing .title"), ["Polled"]);
    assert_eq!(home.texts(".article .title"), ["Still here"]);
    assert!(app.page(&feed).await.text(".feed-error").contains("503"));
}

#[tokio::test]
async fn a_single_failure_is_not_flagged() {
    let app = TestApp::spawn_logged_in().await;
    subscribed(&app, &["A"]).await;
    app.serve_response("/feed.xml", ResponseTemplate::new(503))
        .await;

    app.advance(minutes(31)).await;

    assert!(app.page("/").await.texts(".feed.failing").is_empty());
}

#[tokio::test]
async fn refresh_now_fetches_immediately() {
    let app = TestApp::spawn_logged_in().await;
    let feed = subscribed(&app, &["Old"]).await;
    app.serve("/feed.xml", RSS, rss(&["Old", "Fresh"])).await;

    let res = app.post_form(&format!("{feed}/refresh"), &[]).await;

    assert_eq!(location(&res), feed);
    assert!(
        app.page("/")
            .await
            .texts(".article .title")
            .contains(&"Fresh".to_owned())
    );
}

#[tokio::test]
async fn a_successful_refresh_clears_the_failing_flag() {
    let app = TestApp::spawn_logged_in().await;
    let feed = subscribed(&app, &["A"]).await;
    app.serve_response("/feed.xml", ResponseTemplate::new(503))
        .await;
    for _ in 0..3 {
        app.advance(Duration::hours(25)).await;
    }
    app.serve("/feed.xml", RSS, rss(&["A"])).await;

    app.post_form(&format!("{feed}/refresh"), &[]).await;

    assert!(app.page("/").await.texts(".feed.failing").is_empty());
    assert!(app.page(&feed).await.texts(".feed-error").is_empty());
}
