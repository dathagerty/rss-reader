//! Read and Starred state managed from the web UI.

mod common;

use chrono::Duration;
use common::TestApp;

async fn article_href(app: &TestApp, path: &str, title: &str) -> String {
    app.page(path).await.link(title)
}

#[tokio::test]
async fn an_article_can_be_marked_unread_again() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Again"]).await;
    let href = article_href(&app, "/", "Again").await;
    let article = app.open_article(&href).await;

    app.submit(&article, "form.mark-unread").await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".article .title"), ["Again"]);
    assert_eq!(home.texts(".feed .unread-count"), ["1"]);
}

#[tokio::test]
async fn starred_articles_are_listed_whether_read_or_not() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Keeper", "Unread keeper", "Other"])
        .await;
    let keeper = app
        .open_article(&article_href(&app, "/", "Keeper").await)
        .await;
    app.submit(&keeper, "form.star").await;
    let unread_keeper = app
        .page(&article_href(&app, "/", "Unread keeper").await)
        .await;
    app.submit(&unread_keeper, "form.star").await;

    let mut starred = app.page("/starred").await.texts(".article .title");
    starred.sort();

    assert_eq!(starred, ["Keeper", "Unread keeper"]);
}

#[tokio::test]
async fn unstarring_removes_from_the_starred_view() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Fleeting"]).await;
    let href = article_href(&app, "/", "Fleeting").await;
    app.submit(&app.page(&href).await, "form.star").await;

    app.submit(&app.page(&href).await, "form.unstar").await;

    assert!(app.page("/starred").await.texts(".article").is_empty());
}

#[tokio::test]
async fn the_article_page_shows_starred_state() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Shiny"]).await;
    let href = article_href(&app, "/", "Shiny").await;

    app.submit(&app.page(&href).await, "form.star").await;

    let page = app.page(&href).await;
    assert_eq!(page.texts("form.unstar").len(), 1);
    assert!(page.texts("form.star").is_empty());
}

#[tokio::test]
async fn mark_all_read_clears_the_unread_view() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/a.xml", "A", &["a1", "a2"]).await;
    app.feed_with("/b.xml", "B", &["b1"]).await;

    app.submit(&app.page("/").await, "form.mark-all-read").await;

    assert!(app.page("/").await.texts(".article").is_empty());
}

#[tokio::test]
async fn mark_all_read_for_a_feed_leaves_other_feeds_alone() {
    let app = TestApp::spawn_logged_in().await;
    let a = app.feed_with("/a.xml", "A", &["a1", "a2"]).await;
    app.feed_with("/b.xml", "B", &["b1"]).await;

    app.submit(&app.page(&a).await, "form.mark-all-read").await;

    assert_eq!(app.page("/").await.texts(".article .title"), ["b1"]);
}

#[tokio::test]
async fn mark_all_read_for_a_folder_leaves_other_folders_alone() {
    let app = TestApp::spawn_logged_in().await;
    let a = app.feed_with("/a.xml", "A", &["a1"]).await;
    app.feed_with("/b.xml", "B", &["b1"]).await;
    app.post_form("/folders", &[("name", "Box")]).await;
    let folder = app.page("/folders").await.link("Box");
    let folder_id = folder.trim_start_matches("/folders/").to_owned();
    app.post_form(
        &format!("{a}/settings"),
        &[("title", ""), ("folder", &folder_id), ("interval", "")],
    )
    .await;

    app.submit(&app.page(&folder).await, "form.mark-all-read")
        .await;

    assert_eq!(app.page("/").await.texts(".article .title"), ["b1"]);
}

#[tokio::test]
async fn mark_all_read_spares_articles_that_arrived_after_the_page_was_shown() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/a.xml", "A", &["Seen on screen"]).await;
    let shown = app.page("/").await;
    app.serve(
        "/a.xml",
        "application/rss+xml",
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>A</title>
<item><guid>/a.xmlSeen on screen</guid><title>Seen on screen</title></item>
<item><guid>late</guid><title>Arrived later</title></item></channel></rss>"#,
    )
    .await;
    app.advance(Duration::minutes(31)).await;

    app.submit(&shown, "form.mark-all-read").await;

    assert_eq!(
        app.page("/").await.texts(".article .title"),
        ["Arrived later"]
    );
}

#[tokio::test]
async fn unsubscribing_keeps_starred_articles() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app
        .feed_with("/f.xml", "Leaving", &["Treasure", "Junk"])
        .await;
    let href = article_href(&app, "/", "Treasure").await;
    app.submit(&app.page(&href).await, "form.star").await;

    app.post_form(&format!("{feed}/unsubscribe"), &[]).await;

    let home = app.page("/").await;
    assert!(home.texts(".feed").is_empty(), "Feed no longer listed");
    let starred = app.page("/starred").await;
    assert_eq!(starred.texts(".article .title"), ["Treasure"]);
    assert!(starred.text(".article .meta").starts_with("Leaving"));
    assert_eq!(app.page(&href).await.text("h1"), "Treasure");
}

#[tokio::test]
async fn an_unsubscribed_feed_is_no_longer_polled() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/f.xml", "Leaving", &["Treasure"]).await;
    let href = article_href(&app, "/", "Treasure").await;
    app.submit(&app.page(&href).await, "form.star").await;
    app.post_form(&format!("{feed}/unsubscribe"), &[]).await;
    let before = app.upstream_requests("/f.xml").await.len();

    app.advance(Duration::hours(2)).await;

    assert_eq!(app.upstream_requests("/f.xml").await.len(), before);
}

#[tokio::test]
async fn resubscribing_after_unsubscribing_works() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app
        .feed_with("/f.xml", "Back", &["Treasure", "Other"])
        .await;
    let href = article_href(&app, "/", "Treasure").await;
    app.submit(&app.page(&href).await, "form.star").await;
    app.post_form(&format!("{feed}/unsubscribe"), &[]).await;

    app.subscribe(&app.upstream_url("/f.xml")).await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .title"), ["Back"]);
    assert!(home.texts(".article .title").contains(&"Other".to_owned()));
}

#[tokio::test]
async fn the_article_list_marks_starred_articles() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Starry", "Plain"]).await;
    let href = article_href(&app, "/", "Starry").await;
    app.submit(&app.page(&href).await, "form.star").await;

    assert_eq!(
        app.page("/").await.texts(".article.starred .title"),
        ["Starry"]
    );
}

#[tokio::test]
async fn keyboard_shortcuts_are_available_on_list_and_article_pages() {
    // The shortcuts run in the browser; here we only check the pages load
    // the script and mark up items for it.
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Keys"]).await;
    let home = app.page("/").await;

    assert_eq!(home.attrs("script[src='/static/app.js']", "src").len(), 1);
    assert_eq!(
        home.attrs(".article[data-article-id]", "data-article-id")
            .len(),
        1
    );
    assert_eq!(app.get("/static/app.js").await.status(), 200);
}
