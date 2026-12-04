//! OPML import and export.

mod common;

use chrono::Duration;
use common::{Page, TestApp};

async fn import(app: &TestApp, opml: &str) -> reqwest::Response {
    app.post_file("/opml/import", "file", "subscriptions.opml", opml)
        .await
}

fn opml(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0"><head><title>Mine</title></head><body>{body}</body></opml>"#
    )
}

async fn serve_feed(app: &TestApp, path: &str, title: &str) {
    app.serve_also(
        path,
        "application/rss+xml",
        format!(
            r#"<?xml version="1.0"?><rss version="2.0"><channel><title>{title}</title>
<item><guid>{path}</guid><title>Post from {title}</title></item></channel></rss>"#
        ),
    )
    .await;
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[tokio::test]
async fn importing_creates_feeds_and_folders_from_outlines() {
    let app = TestApp::spawn_logged_in().await;
    let url = |p: &str| app.upstream_url(p);

    let res = import(
        &app,
        &opml(&format!(
            r#"<outline text="Tech">
                 <outline type="rss" text="Rusty" xmlUrl="{}"/>
                 <outline type="rss" text="Webby" xmlUrl="{}"/>
               </outline>
               <outline type="rss" text="Loose" xmlUrl="{}"/>"#,
            url("/rust.xml"),
            url("/web.xml"),
            url("/loose.xml")
        )),
    )
    .await;

    assert_eq!(res.status(), 200);
    let report = Page::new(&res.text().await.unwrap());
    assert_eq!(report.text(".added-count"), "3");
    let home = app.page("/").await;
    assert_eq!(home.texts(".folder .folder-title"), ["Tech"]);
    assert_eq!(
        sorted(home.texts(".folder .feed .title")),
        ["Rusty", "Webby"]
    );
    assert_eq!(home.texts(".unfiled .feed .title"), ["Loose"]);
}

#[tokio::test]
async fn already_subscribed_feeds_are_skipped() {
    let app = TestApp::spawn_logged_in().await;
    serve_feed(&app, "/have.xml", "Have").await;
    app.subscribe(&app.upstream_url("/have.xml")).await;

    let res = import(
        &app,
        &opml(&format!(
            r#"<outline type="rss" text="Have" xmlUrl="{}"/>"#,
            app.upstream_url("/have.xml")
        )),
    )
    .await;

    let report = Page::new(&res.text().await.unwrap());
    assert_eq!(report.text(".added-count"), "0");
    assert_eq!(report.text(".skipped-count"), "1");
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Have"]);
}

#[tokio::test]
async fn unusable_entries_are_reported_as_failed() {
    let app = TestApp::spawn_logged_in().await;

    let res = import(
        &app,
        &opml(
            r#"<outline type="rss" text="Broken" xmlUrl="not a url"/>
                 <outline type="rss" text="FTP" xmlUrl="ftp://example.com/feed"/>"#,
        ),
    )
    .await;

    let report = Page::new(&res.text().await.unwrap());
    assert_eq!(report.text(".failed-count"), "2");
    assert_eq!(sorted(report.texts(".failed .title")), ["Broken", "FTP"]);
}

#[tokio::test]
async fn deeply_nested_feeds_go_into_the_nearest_folder() {
    let app = TestApp::spawn_logged_in().await;

    import(
        &app,
        &opml(&format!(
            r#"<outline text="Outer"><outline text="Inner">
                 <outline type="rss" text="Deep" xmlUrl="{}"/>
               </outline></outline>"#,
            app.upstream_url("/deep.xml")
        )),
    )
    .await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".folder .feed .title"), ["Deep"]);
    let folder = home
        .texts(".folder")
        .into_iter()
        .find(|f| f.contains("Deep"))
        .unwrap();
    assert!(folder.starts_with("Inner"), "{folder}");
}

#[tokio::test]
async fn the_category_attribute_files_unnested_feeds() {
    let app = TestApp::spawn_logged_in().await;

    import(
        &app,
        &opml(&format!(
            r#"<outline type="rss" text="Categorised" category="/News/World" xmlUrl="{}"/>"#,
            app.upstream_url("/c.xml")
        )),
    )
    .await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".folder .folder-title"), ["News"]);
    assert_eq!(home.texts(".folder .feed .title"), ["Categorised"]);
}

#[tokio::test]
async fn imported_feeds_are_fetched_by_the_scheduler() {
    let app = TestApp::spawn_logged_in().await;
    serve_feed(&app, "/later.xml", "Later").await;

    import(
        &app,
        &opml(&format!(
            r#"<outline type="rss" text="Later" xmlUrl="{}"/>"#,
            app.upstream_url("/later.xml")
        )),
    )
    .await;
    assert!(
        app.upstream_requests("/later.xml").await.is_empty(),
        "import does not fetch"
    );

    app.advance(Duration::minutes(1)).await;

    assert_eq!(
        app.page("/").await.texts(".article .title"),
        ["Post from Later"]
    );
}

#[tokio::test]
async fn a_file_that_is_not_opml_is_rejected() {
    let app = TestApp::spawn_logged_in().await;

    let res = import(&app, "<html><body>nope</body></html>").await;

    assert_eq!(res.status(), 422);
    assert!(
        !Page::new(&res.text().await.unwrap())
            .texts(".error")
            .is_empty()
    );
}

#[tokio::test]
async fn export_round_trips_into_a_fresh_instance() {
    let app = TestApp::spawn_logged_in().await;
    serve_feed(&app, "/a.xml", "Alpha").await;
    serve_feed(&app, "/b.xml", "Beta").await;
    let alpha = app.subscribe(&app.upstream_url("/a.xml")).await;
    app.subscribe(&app.upstream_url("/b.xml")).await;
    app.post_form("/folders", &[("name", "Greek")]).await;
    let folder = app
        .page("/folders")
        .await
        .link("Greek")
        .trim_start_matches("/folders/")
        .to_owned();
    let alpha = common::location(&alpha).to_owned();
    app.post_form(
        &format!("{alpha}/settings"),
        &[("title", "My Alpha"), ("folder", &folder), ("interval", "")],
    )
    .await;

    let export = app.get("/opml/export").await;
    assert_eq!(export.status(), 200);
    assert!(
        export.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains(".opml")
    );
    let exported = export.text().await.unwrap();

    let fresh = TestApp::spawn_logged_in().await;
    import(&fresh, &exported).await;
    let home = fresh.page("/").await;
    assert_eq!(home.texts(".folder .folder-title"), ["Greek"]);
    assert_eq!(
        home.texts(".folder .feed .title"),
        ["My Alpha"],
        "local title exported"
    );
    assert_eq!(home.texts(".unfiled .feed .title"), ["Beta"]);
}

#[tokio::test]
async fn an_imported_custom_name_survives_the_first_fetch() {
    let app = TestApp::spawn_logged_in().await;
    serve_feed(&app, "/later.xml", "Later").await;
    import(
        &app,
        &opml(&format!(
            r#"<outline type="rss" text="My Name" xmlUrl="{}"/>"#,
            app.upstream_url("/later.xml")
        )),
    )
    .await;

    app.advance(Duration::minutes(1)).await;

    assert_eq!(app.page("/").await.texts(".feed .title"), ["My Name"]);
}

#[tokio::test]
async fn an_imported_name_matching_the_feeds_own_title_is_not_kept_as_a_local_name() {
    let app = TestApp::spawn_logged_in().await;
    serve_feed(&app, "/later.xml", "Later").await;
    import(
        &app,
        &opml(&format!(
            r#"<outline type="rss" text="Later" xmlUrl="{}"/>"#,
            app.upstream_url("/later.xml")
        )),
    )
    .await;
    app.advance(Duration::minutes(1)).await;

    let feed = app.page("/").await.link("Later");
    let settings = app.page(&format!("{feed}/settings")).await;

    assert_eq!(settings.attrs("input[name=title]", "value"), [""]);
}

#[tokio::test]
async fn importing_a_feed_kept_only_for_starred_articles_follows_it_again() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/kept.xml", "Kept", &["Treasure"]).await;
    let article = app.page("/").await.link("Treasure");
    app.submit(&app.page(&article).await, "form.star").await;
    app.post_form(&format!("{feed}/unsubscribe"), &[]).await;
    assert!(app.page("/").await.texts(".feed").is_empty());

    let res = import(
        &app,
        &opml(&format!(
            r#"<outline type="rss" text="Kept" xmlUrl="{}"/>"#,
            app.upstream_url("/kept.xml")
        )),
    )
    .await;

    assert_eq!(
        Page::new(&res.text().await.unwrap()).text(".added-count"),
        "1"
    );
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Kept"]);
}
