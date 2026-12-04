//! Subscribing to a Feed and reading its Articles in the web UI.

mod common;

use common::{TestApp, location};

const RSS: &str = "application/rss+xml";

fn rss(items: &[&str]) -> String {
    format!(
        r#"<?xml version="1.0"?>
<rss version="2.0"><channel>
  <title>Example Blog</title>
  <link>https://blog.example/</link>
  <description>Posts</description>
  {}
</channel></rss>"#,
        items.join("\n")
    )
}

fn item(guid: &str, title: &str, date: &str, body: &str) -> String {
    format!(
        r#"<item><guid>{guid}</guid><title>{title}</title><link>https://blog.example/{guid}</link>
<pubDate>{date}</pubDate><description><![CDATA[{body}]]></description></item>"#
    )
}

async fn subscribed_to(app: &TestApp, body: String) {
    app.serve("/feed.xml", RSS, body).await;
    let res = app.subscribe(&app.upstream_url("/feed.xml")).await;
    assert_eq!(res.status(), 303, "subscribe should redirect");
}

#[tokio::test]
async fn subscribing_to_an_rss_feed_lists_it_with_its_unread_count() {
    let app = TestApp::spawn_logged_in().await;

    subscribed_to(
        &app,
        rss(&[
            &item("a", "First", "Mon, 05 Jan 2026 10:00:00 GMT", "<p>one</p>"),
            &item("b", "Second", "Tue, 06 Jan 2026 10:00:00 GMT", "<p>two</p>"),
        ]),
    )
    .await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .title"), ["Example Blog"]);
    assert_eq!(home.texts(".feed .unread-count"), ["2"]);
}

#[tokio::test]
async fn unread_articles_are_listed_newest_first() {
    let app = TestApp::spawn_logged_in().await;

    subscribed_to(
        &app,
        rss(&[
            &item("a", "Middle", "Tue, 06 Jan 2026 10:00:00 GMT", "x"),
            &item("b", "Oldest", "Mon, 05 Jan 2026 10:00:00 GMT", "x"),
            &item("c", "Newest", "Wed, 07 Jan 2026 10:00:00 GMT", "x"),
        ]),
    )
    .await;

    assert_eq!(
        app.page("/").await.texts(".article .title"),
        ["Newest", "Middle", "Oldest"]
    );
}

#[tokio::test]
async fn atom_feeds_are_supported() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/atom.xml",
        "application/atom+xml",
        r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Journal</title>
  <id>urn:uuid:feed</id>
  <updated>2026-01-06T10:00:00Z</updated>
  <link href="https://atom.example/"/>
  <entry>
    <title>Atom Entry</title><id>urn:uuid:1</id>
    <link href="https://atom.example/1"/>
    <updated>2026-01-06T10:00:00Z</updated>
    <author><name>Ada</name></author>
    <content type="html">&lt;p&gt;Atom body&lt;/p&gt;</content>
  </entry>
</feed>"#,
    )
    .await;

    app.subscribe(&app.upstream_url("/atom.xml")).await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .title"), ["Atom Journal"]);
    assert_eq!(home.texts(".article .title"), ["Atom Entry"]);
}

#[tokio::test]
async fn json_feeds_are_supported() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/feed.json",
        "application/feed+json",
        r#"{
  "version": "https://jsonfeed.org/version/1.1",
  "title": "JSON Notes",
  "home_page_url": "https://json.example/",
  "items": [
    {"id": "1", "title": "JSON Item", "url": "https://json.example/1",
     "content_html": "<p>JSON body</p>", "date_published": "2026-01-06T10:00:00Z"}
  ]
}"#,
    )
    .await;

    app.subscribe(&app.upstream_url("/feed.json")).await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .title"), ["JSON Notes"]);
    assert_eq!(home.texts(".article .title"), ["JSON Item"]);
}

#[tokio::test]
async fn article_view_shows_sanitised_content_with_attribution() {
    let app = TestApp::spawn_logged_in().await;
    subscribed_to(
        &app,
        rss(&[&item(
            "a",
            "Hello",
            "Mon, 05 Jan 2026 10:00:00 GMT",
            r#"<p onclick="steal()">Safe text</p><script>steal()</script><img src="/pic.png">"#,
        )]),
    )
    .await;

    let home = app.page("/").await;
    let article = app.open_article(&home.link("Hello")).await;

    assert_eq!(article.text("h1"), "Hello");
    assert_eq!(article.text(".article-feed"), "Example Blog");
    assert_eq!(
        article.attrs("a.original", "href"),
        ["https://blog.example/a"]
    );
    let body = article.html(".article-body");
    assert!(body.contains("Safe text"), "{body}");
    assert!(!body.contains("script"), "{body}");
    assert!(!body.contains("onclick"), "{body}");
    assert!(
        body.contains(r#"src="https://blog.example/pic.png""#),
        "relative URLs resolved: {body}"
    );
}

#[tokio::test]
async fn opening_an_article_marks_it_read() {
    let app = TestApp::spawn_logged_in().await;
    subscribed_to(
        &app,
        rss(&[
            &item("a", "First", "Mon, 05 Jan 2026 10:00:00 GMT", "x"),
            &item("b", "Second", "Tue, 06 Jan 2026 10:00:00 GMT", "x"),
        ]),
    )
    .await;

    let home = app.page("/").await;
    app.open_article(&home.link("First")).await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .unread-count"), ["1"]);
    assert_eq!(home.texts(".article .title"), ["Second"]);
}

#[tokio::test]
async fn merely_loading_an_article_page_does_not_mark_it_read() {
    // ADR 0003: outside OPDS, GET never changes state. The browser marks Read
    // with a follow-up POST once the page is shown.
    let app = TestApp::spawn_logged_in().await;
    subscribed_to(
        &app,
        rss(&[&item("a", "First", "Mon, 05 Jan 2026 10:00:00 GMT", "x")]),
    )
    .await;

    let home = app.page("/").await;
    app.page(&home.link("First")).await;

    assert_eq!(app.page("/").await.texts(".feed .unread-count"), ["1"]);
}

#[tokio::test]
async fn refetching_updates_articles_in_place_and_keeps_them_read() {
    let app = TestApp::spawn_logged_in().await;
    subscribed_to(
        &app,
        rss(&[&item(
            "a",
            "Original",
            "Mon, 05 Jan 2026 10:00:00 GMT",
            "<p>first draft</p>",
        )]),
    )
    .await;
    let home = app.page("/").await;
    let href = home.link("Original");
    app.open_article(&href).await;

    subscribed_to(
        &app,
        rss(&[
            &item(
                "a",
                "Original",
                "Mon, 05 Jan 2026 10:00:00 GMT",
                "<p>corrected</p>",
            ),
            &item("b", "Brand new", "Tue, 06 Jan 2026 10:00:00 GMT", "x"),
        ]),
    )
    .await;

    let home = app.page("/").await;
    assert_eq!(
        home.texts(".feed .title"),
        ["Example Blog"],
        "no duplicate Feed"
    );
    assert_eq!(
        home.texts(".article .title"),
        ["Brand new"],
        "edited Article stays Read"
    );
    assert!(
        app.page(&href)
            .await
            .html(".article-body")
            .contains("corrected")
    );
}

#[tokio::test]
async fn items_without_guid_are_recognised_by_link_then_by_title_and_date() {
    let app = TestApp::spawn_logged_in().await;
    let feed = |linked_title: &str| {
        rss(&[
            &format!(
                "<item><title>{linked_title}</title><link>https://blog.example/linked</link>\
                 <pubDate>Mon, 05 Jan 2026 10:00:00 GMT</pubDate></item>"
            ),
            "<item><title>Bare</title><pubDate>Tue, 06 Jan 2026 10:00:00 GMT</pubDate>\
             <description>no link, no guid</description></item>",
        ])
    };
    subscribed_to(&app, feed("Linked")).await;

    subscribed_to(&app, feed("Linked (retitled)")).await;

    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .unread-count"), ["2"]);
    assert_eq!(home.texts(".article .title"), ["Bare", "Linked (retitled)"]);
}

#[tokio::test]
async fn the_same_story_in_two_feeds_stays_two_articles() {
    let app = TestApp::spawn_logged_in().await;
    let story = item("same", "Shared story", "Mon, 05 Jan 2026 10:00:00 GMT", "x");
    app.serve("/one.xml", RSS, rss(&[&story])).await;
    app.serve_also(
        "/two.xml",
        RSS,
        rss(&[&story]).replace("Example Blog", "Mirror"),
    )
    .await;

    app.subscribe(&app.upstream_url("/one.xml")).await;
    app.subscribe(&app.upstream_url("/two.xml")).await;

    assert_eq!(
        app.page("/").await.texts(".article .title"),
        ["Shared story", "Shared story"]
    );
}

#[tokio::test]
async fn a_page_that_is_not_a_feed_is_rejected() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/page",
        "text/html",
        "<html><body>Just a page</body></html>",
    )
    .await;

    let res = app.subscribe(&app.upstream_url("/page")).await;

    assert_eq!(res.status(), 422);
    assert!(
        !common::Page::new(&res.text().await.unwrap())
            .texts(".error")
            .is_empty()
    );
    assert!(app.page("/").await.texts(".feed").is_empty());
}

#[tokio::test]
async fn an_unreachable_url_is_rejected() {
    let app = TestApp::spawn_logged_in().await;

    let res = app.subscribe(&app.upstream_url("/missing.xml")).await;

    assert_eq!(res.status(), 422);
    assert!(app.page("/").await.texts(".feed").is_empty());
}

#[tokio::test]
async fn article_lists_are_paginated() {
    let app = TestApp::spawn_logged_in().await;
    let items: Vec<String> = (1..=60)
        .map(|n| {
            item(
                &format!("p{n}"),
                &format!("Post {n}"),
                &format!("Mon, 05 Jan 2026 10:{:02}:00 GMT", n % 60),
                "x",
            )
        })
        .collect();
    let items: Vec<&str> = items.iter().map(String::as_str).collect();
    subscribed_to(&app, rss(&items)).await;

    let first = app.page("/").await;
    let second = app.page(&first.link("Older")).await;

    assert_eq!(first.texts(".article").len(), 50);
    assert_eq!(second.texts(".article").len(), 10);
}

#[tokio::test]
async fn a_feed_page_lists_only_that_feeds_articles() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/one.xml",
        RSS,
        rss(&[&item("a", "From one", "Mon, 05 Jan 2026 10:00:00 GMT", "x")]),
    )
    .await;
    app.serve_also(
        "/two.xml",
        RSS,
        rss(&[&item("b", "From two", "Mon, 05 Jan 2026 10:00:00 GMT", "x")])
            .replace("Example Blog", "Other Blog"),
    )
    .await;
    app.subscribe(&app.upstream_url("/one.xml")).await;
    app.subscribe(&app.upstream_url("/two.xml")).await;

    let home = app.page("/").await;
    let feed_page = app.page(&home.link("Other Blog")).await;

    assert_eq!(feed_page.texts(".article .title"), ["From two"]);
}

#[tokio::test]
async fn subscribing_redirects_to_the_new_feed() {
    let app = TestApp::spawn_logged_in().await;
    app.serve("/feed.xml", RSS, rss(&[])).await;

    let res = app.subscribe(&app.upstream_url("/feed.xml")).await;

    assert!(location(&res).starts_with("/feeds/"), "{}", location(&res));
}

#[tokio::test]
async fn plain_text_titles_keep_their_angle_brackets() {
    let app = TestApp::spawn_logged_in().await;

    subscribed_to(
        &app,
        rss(&[&item(
            "a",
            "Using &lt;details&gt; &amp; friends",
            "Mon, 05 Jan 2026 10:00:00 GMT",
            "x",
        )]),
    )
    .await;

    assert_eq!(
        app.page("/").await.texts(".article .title"),
        ["Using <details> & friends"]
    );
}

#[tokio::test]
async fn html_titles_are_reduced_to_text() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/atom.xml",
        "application/atom+xml",
        r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom</title><id>urn:f</id><updated>2026-01-06T10:00:00Z</updated>
  <entry>
    <title type="html">&lt;em&gt;Emphatic&lt;/em&gt; title</title><id>urn:1</id>
    <updated>2026-01-06T10:00:00Z</updated>
  </entry>
</feed>"#,
    )
    .await;

    app.subscribe(&app.upstream_url("/atom.xml")).await;

    assert_eq!(
        app.page("/").await.texts(".article .title"),
        ["Emphatic title"]
    );
}
