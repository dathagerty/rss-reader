//! Folders and per-Feed settings.

mod common;

use chrono::Duration;
use common::{Page, TestApp, location};

async fn create_folder(app: &TestApp, name: &str) -> reqwest::Response {
    app.post_form("/folders", &[("name", name)]).await
}

async fn folder_id(app: &TestApp, name: &str) -> String {
    let folders = app.page("/folders").await;
    let href = folders.link(name);
    href.trim_start_matches("/folders/").to_owned()
}

async fn settings(app: &TestApp, feed: &str, fields: &[(&str, &str)]) -> reqwest::Response {
    // Start from the form's current values, as a browser would submit it.
    let form = app.page(&format!("{feed}/settings")).await;
    let mut values: Vec<(String, String)> = vec![
        (
            "title".into(),
            form.attrs("input[name=title]", "value")
                .pop()
                .unwrap_or_default(),
        ),
        (
            "folder".into(),
            form.attrs("select[name=folder] option[selected]", "value")
                .pop()
                .unwrap_or_default(),
        ),
        (
            "interval".into(),
            form.attrs("input[name=interval]", "value")
                .pop()
                .unwrap_or_default(),
        ),
    ];
    for (k, v) in fields {
        values.retain(|(name, _)| name != k);
        values.push(((*k).into(), (*v).into()));
    }
    let pairs: Vec<(&str, &str)> = values
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    app.post_form(&format!("{feed}/settings"), &pairs).await
}

#[tokio::test]
async fn feeds_are_grouped_by_folder_with_unread_counts() {
    let app = TestApp::spawn_logged_in().await;
    let tech = app.feed_with("/tech.xml", "Tech Feed", &["t1", "t2"]).await;
    app.feed_with("/misc.xml", "Misc Feed", &["m1"]).await;
    create_folder(&app, "Tech").await;
    let tech_id = folder_id(&app, "Tech").await;

    settings(&app, &tech, &[("folder", &tech_id)]).await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".folder .folder-title"), ["Tech"]);
    assert_eq!(home.texts(".folder .folder-unread"), ["2"]);
    assert_eq!(home.texts(".folder .feed .title"), ["Tech Feed"]);
    assert_eq!(home.texts(".unfiled .feed .title"), ["Misc Feed"]);
}

#[tokio::test]
async fn folder_names_are_unique() {
    let app = TestApp::spawn_logged_in().await;
    create_folder(&app, "News").await;

    let res = create_folder(&app, "news").await;

    assert_eq!(res.status(), 422);
    assert_eq!(app.page("/folders").await.texts(".folder-name"), ["News"]);
}

#[tokio::test]
async fn folders_can_be_renamed() {
    let app = TestApp::spawn_logged_in().await;
    create_folder(&app, "Nwes").await;
    let id = folder_id(&app, "Nwes").await;

    app.post_form(&format!("/folders/{id}/rename"), &[("name", "News")])
        .await;

    assert_eq!(app.page("/folders").await.texts(".folder-name"), ["News"]);
}

#[tokio::test]
async fn deleting_a_folder_leaves_its_feeds_unfiled() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/a.xml", "Kept Feed", &["a"]).await;
    create_folder(&app, "Doomed").await;
    let id = folder_id(&app, "Doomed").await;
    settings(&app, &feed, &[("folder", &id)]).await;

    app.post_form(&format!("/folders/{id}/delete"), &[]).await;

    let home = app.page("/").await;
    assert!(home.texts(".folder").is_empty());
    assert_eq!(home.texts(".unfiled .feed .title"), ["Kept Feed"]);
}

#[tokio::test]
async fn the_article_list_can_be_scoped_to_a_folder() {
    let app = TestApp::spawn_logged_in().await;
    let inside = app.feed_with("/in.xml", "Inside", &["In story"]).await;
    app.feed_with("/out.xml", "Outside", &["Out story"]).await;
    create_folder(&app, "Box").await;
    let id = folder_id(&app, "Box").await;
    settings(&app, &inside, &[("folder", &id)]).await;

    let folder_page = app.page(&format!("/folders/{id}")).await;

    assert_eq!(folder_page.texts(".article .title"), ["In story"]);
}

#[tokio::test]
async fn a_feed_can_be_moved_out_of_its_folder() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/a.xml", "Mover", &["a"]).await;
    create_folder(&app, "Box").await;
    let id = folder_id(&app, "Box").await;
    settings(&app, &feed, &[("folder", &id)]).await;

    settings(&app, &feed, &[("folder", "")]).await;

    assert_eq!(
        app.page("/").await.texts(".unfiled .feed .title"),
        ["Mover"]
    );
}

#[tokio::test]
async fn a_local_title_replaces_the_feeds_own_everywhere() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/a.xml", "dull-feed-title", &["Story"]).await;

    settings(&app, &feed, &[("title", "Nice Name")]).await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .title"), ["Nice Name"]);
    assert!(home.text(".article .meta").starts_with("Nice Name"));
    assert_eq!(app.page(&feed).await.text("h1"), "Nice Name");
    let article = app.page(&home.link("Story")).await;
    assert_eq!(article.text(".article-feed"), "Nice Name");
}

#[tokio::test]
async fn the_local_title_survives_refreshes_and_can_be_cleared() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/a.xml", "Original", &["Story"]).await;
    settings(&app, &feed, &[("title", "Mine")]).await;

    app.post_form(&format!("{feed}/refresh"), &[]).await;
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Mine"]);

    settings(&app, &feed, &[("title", "")]).await;
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Original"]);
}

#[tokio::test]
async fn a_feeds_own_polling_interval_overrides_the_default() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/a.xml", "Quick", &["a"]).await;
    settings(&app, &feed, &[("interval", "10")]).await;
    app.post_form(&format!("{feed}/refresh"), &[]).await; // reschedule from now
    let before = app.upstream_requests("/a.xml").await.len();

    app.advance(Duration::minutes(11)).await;

    assert_eq!(app.upstream_requests("/a.xml").await.len(), before + 1);
}

#[tokio::test]
async fn unsubscribing_removes_the_feed_and_its_articles() {
    let app = TestApp::spawn_logged_in().await;
    let gone = app.feed_with("/gone.xml", "Gone", &["Bye"]).await;
    app.feed_with("/stay.xml", "Stay", &["Hi"]).await;

    let res = app.post_form(&format!("{gone}/unsubscribe"), &[]).await;

    assert_eq!(location(&res), "/");
    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .title"), ["Stay"]);
    assert_eq!(home.texts(".article .title"), ["Hi"]);
    assert_eq!(app.get(&gone).await.status(), 404);
}

#[tokio::test]
async fn the_settings_form_shows_current_values() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/a.xml", "Feed", &["a"]).await;
    create_folder(&app, "Box").await;
    let id = folder_id(&app, "Box").await;
    settings(
        &app,
        &feed,
        &[("folder", &id), ("title", "Named"), ("interval", "45")],
    )
    .await;

    let form: Page = app.page(&format!("{feed}/settings")).await;

    assert_eq!(form.attrs("input[name=title]", "value"), ["Named"]);
    assert_eq!(
        form.attrs("select[name=folder] option[selected]", "value"),
        [id]
    );
    assert_eq!(form.attrs("input[name=interval]", "value"), ["45"]);
}
