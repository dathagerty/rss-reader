//! Agents search and act on the owner's behalf, within limits.

mod common;

use common::TestApp;
use common::mcp::{self, call, call_raw};
use serde_json::{Value, json};

async fn ids_by_title(client: &mcp::Client) -> Vec<(String, Value)> {
    let listing = call(client, "list_articles", json!({})).await;
    listing["articles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["title"].as_str().unwrap().to_owned(), a["id"].clone()))
        .collect()
}

fn id_of(ids: &[(String, Value)], title: &str) -> Value {
    ids.iter().find(|(t, _)| t == title).unwrap().1.clone()
}

#[tokio::test]
async fn the_tool_list_is_exactly_the_agreed_set() {
    let app = TestApp::spawn_logged_in().await;
    let client = mcp::client(&app).await;

    let mut names: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();

    assert_eq!(
        names,
        [
            "add_feed",
            "get_article",
            "list_articles",
            "list_feeds",
            "search_articles",
            "set_read",
            "set_starred"
        ]
    );
}

#[tokio::test]
async fn search_matches_the_web_ui_and_returns_no_bodies() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with(
        "/f.xml",
        "Feed",
        &["Narwhal facts", "Narwhal myths", "Otters"],
    )
    .await;
    app.open_article(&app.page("/").await.link("Narwhal myths"))
        .await;
    let client = mcp::client(&app).await;

    let results = call(&client, "search_articles", json!({"query": "narwhal"})).await;

    let mut found: Vec<String> = results["articles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap().to_owned())
        .collect();
    found.sort();
    let mut web = app.page("/search?q=narwhal").await.texts(".result .title");
    web.sort();
    assert_eq!(found, web);
    assert_eq!(found, ["Narwhal facts", "Narwhal myths"]);
    for a in results["articles"].as_array().unwrap() {
        assert!(a.get("content").is_none());
        assert!(a["excerpt"].is_string());
    }
}

#[tokio::test]
async fn set_read_marks_several_articles_and_reports_unknown_ids() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["One", "Two", "Three"])
        .await;
    let client = mcp::client(&app).await;
    let ids = ids_by_title(&client).await;

    let result = call(
        &client,
        "set_read",
        json!({"ids": [id_of(&ids, "One"), id_of(&ids, "Two"), 424_242], "read": true}),
    )
    .await;

    assert_eq!(result["unknown_ids"], json!([424_242]));
    assert_eq!(app.page("/").await.texts(".article .title"), ["Three"]);
}

#[tokio::test]
async fn set_read_false_marks_unread() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Back"]).await;
    app.open_article(&app.page("/").await.link("Back")).await;
    let client = mcp::client(&app).await;
    let ids = ids_by_title(&client).await;

    call(
        &client,
        "set_read",
        json!({"ids": [id_of(&ids, "Back")], "read": false}),
    )
    .await;

    assert_eq!(app.page("/").await.texts(".article .title"), ["Back"]);
}

#[tokio::test]
async fn set_starred_stars_and_unstars() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Keep", "Toss"]).await;
    let client = mcp::client(&app).await;
    let ids = ids_by_title(&client).await;

    call(
        &client,
        "set_starred",
        json!({"ids": [id_of(&ids, "Keep"), id_of(&ids, "Toss")], "starred": true}),
    )
    .await;
    call(
        &client,
        "set_starred",
        json!({"ids": [id_of(&ids, "Toss")], "starred": false}),
    )
    .await;

    assert_eq!(
        app.page("/starred").await.texts(".article .title"),
        ["Keep"]
    );
}

#[tokio::test]
async fn add_feed_subscribes_to_a_sites_rss_feed_by_default() {
    let app = TestApp::spawn_logged_in().await;
    app.serve_also(
        "/",
        "text/html",
        r#"<html><head>
<link rel="alternate" type="application/atom+xml" title="Atom" href="/atom.xml">
<link rel="alternate" type="application/rss+xml" title="RSS" href="/rss.xml">
</head></html>"#,
    )
    .await;
    app.serve_also(
        "/rss.xml",
        "application/rss+xml",
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Site via RSS</title><item><guid>1</guid><title>Hi</title></item></channel></rss>"#,
    )
    .await;
    let client = mcp::client(&app).await;

    let result = call(&client, "add_feed", json!({"url": app.upstream_url("/")})).await;

    assert_eq!(result["feed"]["title"], "Site via RSS");
    assert_eq!(result["feed"]["url"], app.upstream_url("/rss.xml"));
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Site via RSS"]);
}

#[tokio::test]
async fn add_feed_accepts_a_direct_feed_url() {
    let app = TestApp::spawn_logged_in().await;
    app.serve_also(
        "/feed.xml",
        "application/rss+xml",
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Direct</title></channel></rss>"#,
    )
    .await;
    let client = mcp::client(&app).await;

    let result = call(
        &client,
        "add_feed",
        json!({"url": app.upstream_url("/feed.xml")}),
    )
    .await;

    assert_eq!(result["feed"]["title"], "Direct");
}

#[tokio::test]
async fn add_feed_on_a_page_without_feeds_is_a_tool_error() {
    let app = TestApp::spawn_logged_in().await;
    app.serve_also("/", "text/html", "<html><body>Nothing here</body></html>")
        .await;
    let client = mcp::client(&app).await;

    let result = call_raw(&client, "add_feed", json!({"url": app.upstream_url("/")})).await;

    assert_eq!(result.is_error, Some(true));
    assert!(app.page("/").await.texts(".feed").is_empty());
}
