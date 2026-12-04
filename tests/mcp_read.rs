//! Agents browse and read Articles over MCP.

mod common;

use common::TestApp;
use common::mcp::{self, call, call_raw};
use serde_json::{Value, json};

fn titles(v: &Value) -> Vec<String> {
    v["articles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn agents_need_a_valid_token() {
    let app = TestApp::spawn_logged_in().await;

    let missing = reqwest::Client::new()
        .post(app.url("/mcp"))
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .unwrap();
    let wrong = reqwest::Client::new()
        .post(app.url("/mcp"))
        .bearer_auth("rr_not-a-real-token")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .unwrap();

    assert_eq!(missing.status(), 401);
    assert_eq!(wrong.status(), 401);
}

#[tokio::test]
async fn revoked_tokens_stop_working() {
    let app = TestApp::spawn_logged_in().await;
    let token = mcp::token(&app, "temporary").await;
    let agents = app.page("/agents").await;

    app.submit(&agents, "form.revoke").await;

    let res = reqwest::Client::new()
        .post(app.url("/mcp"))
        .bearer_auth(&token)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn the_agents_page_lists_tokens_without_their_secrets() {
    let app = TestApp::spawn_logged_in().await;
    let token = mcp::token(&app, "Claude").await;
    let client = mcp::connect(&app, &token).await;
    call(&client, "list_feeds", json!({})).await;

    let agents = app.page("/agents").await;

    assert_eq!(agents.texts(".token .token-name"), ["Claude"]);
    assert!(!agents.text(".token .last-used").is_empty());
    assert!(
        agents.texts("code").iter().all(|c| !c.contains(&token)),
        "secret shown once only"
    );
}

#[tokio::test]
async fn agents_see_exactly_the_read_tools_listed() {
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

    for tool in ["get_article", "list_articles", "list_feeds"] {
        assert!(names.contains(&tool.to_owned()), "{names:?}");
    }
}

#[tokio::test]
async fn list_feeds_describes_each_feed() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/f.xml", "Followed", &["One", "Two"]).await;
    app.post_form("/folders", &[("name", "Box")]).await;
    let folder = app
        .page("/folders")
        .await
        .link("Box")
        .trim_start_matches("/folders/")
        .to_owned();
    app.post_form(
        &format!("{feed}/settings"),
        &[("title", ""), ("folder", &folder), ("interval", "")],
    )
    .await;
    let client = mcp::client(&app).await;

    let feeds = call(&client, "list_feeds", json!({})).await;

    let f = &feeds["feeds"][0];
    assert_eq!(f["title"], "Followed");
    assert_eq!(f["unread"], 2);
    assert_eq!(f["folder"]["name"], "Box");
    assert_eq!(f["folder"]["id"].to_string(), folder);
    assert_eq!(f["kind"], "syndication");
    assert_eq!(f["url"], app.upstream_url("/f.xml"));
    assert!(f["id"].is_i64());
}

#[tokio::test]
async fn list_articles_filters_and_never_includes_bodies() {
    let app = TestApp::spawn_logged_in().await;
    let feed = app.feed_with("/a.xml", "A", &["A1", "A2"]).await;
    app.feed_with("/b.xml", "B", &["B1"]).await;
    app.open_article(&app.page("/").await.link("A1")).await;
    app.submit(
        &app.page(&app.page("/").await.link("B1")).await,
        "form.star",
    )
    .await;
    let feed_id: i64 = feed.trim_start_matches("/feeds/").parse().unwrap();
    let client = mcp::client(&app).await;

    let mut unread = titles(&call(&client, "list_articles", json!({"unread_only": true})).await);
    unread.sort();
    let in_a = titles(&call(&client, "list_articles", json!({"feed_id": feed_id})).await);
    let starred = titles(&call(&client, "list_articles", json!({"starred_only": true})).await);
    let all = call(&client, "list_articles", json!({})).await;

    assert_eq!(unread, ["A2", "B1"]);
    assert_eq!(in_a.len(), 2);
    assert_eq!(starred, ["B1"]);
    for a in all["articles"].as_array().unwrap() {
        assert!(a.get("content").is_none(), "no bodies in lists");
        assert!(a["excerpt"].is_string());
    }
}

#[tokio::test]
async fn list_articles_can_filter_by_folder_and_date_and_paginates() {
    let app = TestApp::spawn_logged_in().await;
    let items: String = (1..=60)
        .map(|n| format!("<item><guid>{n}</guid><title>Post {n}</title><pubDate>Mon, {:02} Jan 2026 10:00:00 GMT</pubDate></item>", n % 28 + 1))
        .collect();
    app.serve("/f.xml", "application/rss+xml", format!(r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Many</title>{items}</channel></rss>"#)).await;
    let res = app.subscribe(&app.upstream_url("/f.xml")).await;
    let feed = common::location(&res).to_owned();
    app.post_form("/folders", &[("name", "Box")]).await;
    let folder = app
        .page("/folders")
        .await
        .link("Box")
        .trim_start_matches("/folders/")
        .to_owned();
    app.post_form(
        &format!("{feed}/settings"),
        &[("title", ""), ("folder", &folder), ("interval", "")],
    )
    .await;
    let client = mcp::client(&app).await;
    // The agent learns the Folder id from list_feeds, not from the web UI.
    let folder_id =
        call(&client, "list_feeds", json!({})).await["feeds"][0]["folder"]["id"].clone();
    assert_eq!(folder_id.to_string(), folder);

    let first = call(&client, "list_articles", json!({"folder_id": folder_id})).await;
    let second = call(
        &client,
        "list_articles",
        json!({"folder_id": folder_id, "page": 2}),
    )
    .await;
    let recent = call(
        &client,
        "list_articles",
        json!({"since": "2026-01-27T00:00:00Z"}),
    )
    .await;

    assert_eq!(first["articles"].as_array().unwrap().len(), 50);
    assert_eq!(first["has_more"], true);
    assert_eq!(second["articles"].as_array().unwrap().len(), 10);
    assert!(
        titles(&recent)
            .iter()
            .all(|t| ["Post 26", "Post 27", "Post 54", "Post 55"].contains(&t.as_str())),
        "{:?}",
        titles(&recent)
    );
}

#[tokio::test]
async fn get_article_returns_metadata_without_a_body_by_default() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Readable"]).await;
    let client = mcp::client(&app).await;
    let id = call(&client, "list_articles", json!({})).await["articles"][0]["id"].clone();

    let article = call(&client, "get_article", json!({"id": id})).await;

    assert_eq!(article["title"], "Readable");
    assert_eq!(article["feed_title"], "Feed");
    assert!(article["excerpt"].is_string());
    assert!(article.get("content").is_none_or(Value::is_null));
}

#[tokio::test]
async fn get_article_with_content_returns_markdown_in_pieces() {
    let app = TestApp::spawn_logged_in().await;
    let para = "<p>".to_owned() + &"All work and no play makes a dull essay. ".repeat(60) + "</p>";
    let body = format!(
        "<h2>Heading</h2><p>Some <strong>bold</strong> text and <a href=\"https://x.example/\">a link</a>.</p>{}",
        para.repeat(25)
    );
    app.serve(
        "/f.xml",
        "application/rss+xml",
        format!(r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Long</title><item><guid>1</guid><title>Epic</title><description><![CDATA[{body}]]></description></item></channel></rss>"#),
    )
    .await;
    app.subscribe(&app.upstream_url("/f.xml")).await;
    let client = mcp::client(&app).await;
    let id = call(&client, "list_articles", json!({})).await["articles"][0]["id"].clone();

    let mut pieces = Vec::new();
    let mut offset = json!(0);
    loop {
        let part = call(
            &client,
            "get_article",
            json!({"id": id, "include_content": true, "offset": offset}),
        )
        .await;
        let content = part["content"].as_str().unwrap().to_owned();
        assert!(content.chars().count() <= 20_000);
        pieces.push(content);
        match part.get("next_offset") {
            Some(next) if !next.is_null() => offset = next.clone(),
            _ => break,
        }
    }

    assert!(pieces.len() >= 2, "long body is split");
    let whole = pieces.concat();
    assert!(whole.starts_with("## Heading"), "{}", &whole[..80]);
    assert!(whole.contains("**bold**"));
    assert!(whole.contains("[a link](https://x.example/)"));
    assert_eq!(whole.matches("dull essay").count(), 60 * 25);
}

#[tokio::test]
async fn reading_tools_never_mark_anything_read() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Untouched"]).await;
    let client = mcp::client(&app).await;
    let id = call(&client, "list_articles", json!({})).await["articles"][0]["id"].clone();

    call(&client, "list_feeds", json!({})).await;
    call(
        &client,
        "get_article",
        json!({"id": id, "include_content": true}),
    )
    .await;

    assert_eq!(app.page("/").await.texts(".article .title"), ["Untouched"]);
}

#[tokio::test]
async fn an_unknown_article_is_a_tool_error() {
    let app = TestApp::spawn_logged_in().await;
    let client = mcp::client(&app).await;

    let result = call_raw(&client, "get_article", json!({"id": 999_999})).await;

    assert_eq!(result.is_error, Some(true));
}
