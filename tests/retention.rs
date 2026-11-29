//! Retention keeps storage bounded without losing what the owner keeps.

mod common;

use chrono::Duration;
use common::TestApp;

async fn app_with(retention_days: u32, unread_cap: u32) -> TestApp {
    let app = TestApp::spawn_with(|c| {
        c.retention_days = retention_days;
        c.unread_cap_per_feed = unread_cap;
    })
    .await;
    app.set_password("correct horse battery").await;
    app
}

/// Move time forward (running due work) and log in again, since a long jump
/// outlives the 30-day web session.
async fn later(app: &TestApp, by: Duration) {
    app.advance(by).await;
    app.login("correct horse battery").await;
}

async fn read(app: &TestApp, title: &str) -> String {
    let href = app.page("/").await.link(title);
    app.open_article(&href).await;
    href
}

#[tokio::test]
async fn read_articles_are_deleted_once_past_the_retention_age() {
    let app = app_with(90, 1000).await;
    let feed = app
        .feed_with("/f.xml", "Feed", &["Old news", "Unread"])
        .await;
    read(&app, "Old news").await;

    later(&app, Duration::days(91)).await;

    let feed_page = app.page(&feed).await;
    assert_eq!(feed_page.texts(".article .title"), ["Unread"]);
}

#[tokio::test]
async fn read_articles_younger_than_the_retention_age_are_kept() {
    let app = app_with(90, 1000).await;
    let feed = app.feed_with("/f.xml", "Feed", &["Recent"]).await;
    later(&app, Duration::days(200)).await; // published/seen long ago...
    read(&app, "Recent").await; // ...but only just read

    later(&app, Duration::days(30)).await;

    assert_eq!(app.page(&feed).await.texts(".article .title"), ["Recent"]);
}

#[tokio::test]
async fn the_retention_age_is_configurable() {
    let app = app_with(10, 1000).await;
    let feed = app.feed_with("/f.xml", "Feed", &["Short-lived"]).await;
    read(&app, "Short-lived").await;

    later(&app, Duration::days(11)).await;

    assert!(app.page(&feed).await.texts(".article").is_empty());
}

#[tokio::test]
async fn starred_articles_are_kept_forever() {
    let app = app_with(90, 1000).await;
    app.feed_with("/f.xml", "Feed", &["Treasure"]).await;
    let href = read(&app, "Treasure").await;
    app.submit(&app.page(&href).await, "form.star").await;

    later(&app, Duration::days(400)).await;

    assert_eq!(
        app.page("/starred").await.texts(".article .title"),
        ["Treasure"]
    );
}

#[tokio::test]
async fn unread_articles_beyond_the_cap_are_dropped_oldest_first() {
    let app = app_with(90, 3).await;
    let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Busy</title>
<item><guid>1</guid><title>Oldest</title><pubDate>Mon, 05 Jan 2026 10:00:00 GMT</pubDate></item>
<item><guid>2</guid><title>Older</title><pubDate>Tue, 06 Jan 2026 10:00:00 GMT</pubDate></item>
<item><guid>3</guid><title>Middle</title><pubDate>Wed, 07 Jan 2026 10:00:00 GMT</pubDate></item>
<item><guid>4</guid><title>Newer</title><pubDate>Thu, 08 Jan 2026 10:00:00 GMT</pubDate></item>
<item><guid>5</guid><title>Newest</title><pubDate>Fri, 09 Jan 2026 10:00:00 GMT</pubDate></item>
</channel></rss>"#;
    app.serve("/f.xml", "application/rss+xml", rss).await;
    app.subscribe(&app.upstream_url("/f.xml")).await;

    app.advance(Duration::minutes(1)).await;

    assert_eq!(
        app.page("/").await.texts(".article .title"),
        ["Newest", "Newer", "Middle"]
    );
}

#[tokio::test]
async fn deleted_articles_do_not_come_back_while_still_in_the_feed() {
    let app = app_with(90, 1000).await;
    app.feed_with("/f.xml", "Feed", &["Gone for good"]).await;
    read(&app, "Gone for good").await;
    later(&app, Duration::days(91)).await;

    app.advance(Duration::minutes(31)).await; // polls again; item still upstream

    assert!(app.page("/").await.texts(".article").is_empty());
    assert!(app.page("/search?q=gone").await.texts(".result").is_empty());
}

#[tokio::test]
async fn a_deleted_article_that_leaves_and_reenters_the_feed_is_new_again() {
    let app = app_with(90, 1000).await;
    let feed = app.feed_with("/f.xml", "Feed", &["Phoenix"]).await;
    read(&app, "Phoenix").await;
    later(&app, Duration::days(91)).await;
    app.serve(
        "/f.xml",
        "application/rss+xml",
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Feed</title></channel></rss>"#,
    )
    .await;
    app.post_form(&format!("{feed}/refresh"), &[]).await;

    app.upstream.reset().await;
    app.feed_with("/f.xml", "Feed", &["Phoenix"]).await;

    assert_eq!(app.page("/").await.texts(".article .title"), ["Phoenix"]);
}

#[tokio::test]
async fn deleted_articles_leave_search_and_the_epub_cache() {
    let app = app_with(90, 1000).await;
    app.feed_with("/f.xml", "Feed", &["Cached zebra"]).await;
    let xml = app.opds("/opds/unread").await;
    let epub = xml
        .split("href=\"")
        .map(|s| s.split('"').next().unwrap())
        .find(|h| h.ends_with(".epub"))
        .unwrap()
        .to_owned();
    app.opds_raw(&epub, Some("correct horse battery")).await;
    let cache = app.data_dir().join("epub-cache");
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
    read(&app, "Cached zebra").await;

    later(&app, Duration::days(91)).await;

    assert!(
        app.page("/search?q=zebra")
            .await
            .texts(".result")
            .is_empty()
    );
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
}
