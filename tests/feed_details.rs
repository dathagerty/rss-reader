//! What a Feed's page tells the owner, and how the server identifies itself.

mod common;

use common::{TestApp, location};

const CHANNEL: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel>
<title>Detailed</title><description>Notes on &lt;everything&gt;</description>
<image><url>https://detailed.example/icon.png</url><title>Detailed</title><link>https://detailed.example</link></image>
<item><guid>1</guid><title>One</title></item></channel></rss>"#;

#[tokio::test]
async fn outbound_requests_use_the_configured_user_agent() {
    let app =
        TestApp::spawn_with(|c| c.user_agent = "MyReader/9 (+https://me.example)".into()).await;
    app.set_password("correct horse battery").await;
    app.serve("/f.xml", "application/rss+xml", CHANNEL).await;

    app.subscribe(&app.upstream_url("/f.xml")).await;

    let requests = app.upstream_requests("/f.xml").await;
    assert_eq!(
        requests[0].headers["user-agent"],
        "MyReader/9 (+https://me.example)"
    );
}

#[tokio::test]
async fn the_default_user_agent_names_the_software() {
    let app = TestApp::spawn_logged_in().await;
    app.serve("/f.xml", "application/rss+xml", CHANNEL).await;

    app.subscribe(&app.upstream_url("/f.xml")).await;

    let requests = app.upstream_requests("/f.xml").await;
    assert!(
        requests[0].headers["user-agent"]
            .to_str()
            .unwrap()
            .starts_with("rss-reader/")
    );
}

#[tokio::test]
async fn the_feed_page_shows_description_icon_format_and_folder() {
    let app = TestApp::spawn_logged_in().await;
    app.serve("/f.xml", "application/rss+xml", CHANNEL).await;
    let feed = location(&app.subscribe(&app.upstream_url("/f.xml")).await).to_owned();
    app.post_form("/folders", &[("name", "Reading")]).await;
    let folder = app
        .page("/folders")
        .await
        .link("Reading")
        .trim_start_matches("/folders/")
        .to_owned();
    app.post_form(
        &format!("{feed}/settings"),
        &[
            ("title", ""),
            ("folder", &folder),
            ("interval", ""),
            ("images", "on"),
        ],
    )
    .await;

    let page = app.page(&feed).await;

    assert_eq!(page.text(".feed-description"), "Notes on <everything>");
    assert_eq!(
        page.attrs("img.feed-icon", "src"),
        ["https://detailed.example/icon.png"]
    );
    assert_eq!(page.text(".feed-format"), "RSS");
    assert_eq!(page.text(".feed-folder"), "Reading");
}

#[tokio::test]
async fn atom_and_json_feeds_report_their_format() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/a.xml",
        "application/atom+xml",
        r#"<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom"><title>A</title><id>urn:a</id><updated>2026-01-01T00:00:00Z</updated></feed>"#,
    )
    .await;
    app.serve_also(
        "/j.json",
        "application/feed+json",
        r#"{"version":"https://jsonfeed.org/version/1.1","title":"J","items":[]}"#,
    )
    .await;
    let atom = location(&app.subscribe(&app.upstream_url("/a.xml")).await).to_owned();
    let json = location(&app.subscribe(&app.upstream_url("/j.json")).await).to_owned();

    assert_eq!(app.page(&atom).await.text(".feed-format"), "Atom");
    assert_eq!(app.page(&json).await.text(".feed-format"), "JSON Feed");
}
