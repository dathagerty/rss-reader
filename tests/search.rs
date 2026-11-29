//! Full-text search over Articles.

mod common;

use common::TestApp;

const RSS: &str = "application/rss+xml";

fn item(id: &str, title: &str, body: &str) -> String {
    format!(
        r#"<item><guid>{id}</guid><title>{title}</title><link>https://example.com/{id}</link>
<pubDate>Mon, 05 Jan 2026 10:00:00 GMT</pubDate><description><![CDATA[{body}]]></description></item>"#
    )
}

fn rss(items: &[String]) -> String {
    format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Searchable</title>{}</channel></rss>"#,
        items.concat()
    )
}

async fn with_feed(app: &TestApp, path: &str, items: &[String]) -> String {
    app.serve_also(path, RSS, rss(items)).await;
    let res = app.subscribe(&app.upstream_url(path)).await;
    common::location(&res).to_owned()
}

async fn search(app: &TestApp, q: &str) -> common::Page {
    let url = format!("/search?q={}", urlencode(q));
    app.page(&url).await
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[tokio::test]
async fn finds_a_word_in_a_title() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(
        &app,
        "/f.xml",
        &[
            item("1", "Rustacean gathering", "x"),
            item("2", "Other", "y"),
        ],
    )
    .await;

    assert_eq!(
        search(&app, "rustacean").await.texts(".result .title"),
        ["Rustacean gathering"]
    );
}

#[tokio::test]
async fn finds_a_word_in_the_body_and_highlights_it_in_an_excerpt() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(
        &app,
        "/f.xml",
        &[item(
            "1",
            "Notes",
            "<p>The <b>marmalade</b> recipe needs oranges.</p>",
        )],
    )
    .await;

    let results = search(&app, "marmalade").await;

    assert_eq!(results.texts(".result .title"), ["Notes"]);
    assert_eq!(results.texts(".result .snippet mark"), ["marmalade"]);
}

#[tokio::test]
async fn markup_is_not_searchable() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(
        &app,
        "/f.xml",
        &[item(
            "1",
            "Linky",
            r#"<p><a href="https://x.example">text</a></p>"#,
        )],
    )
    .await;

    assert!(search(&app, "href").await.texts(".result").is_empty());
}

#[tokio::test]
async fn read_articles_are_searchable_too() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(&app, "/f.xml", &[item("1", "Already seen zeppelin", "x")]).await;
    let home = app.page("/").await;
    app.open_article(&home.link("Already seen zeppelin")).await;

    assert_eq!(
        search(&app, "zeppelin").await.texts(".result .title"),
        ["Already seen zeppelin"]
    );
}

#[tokio::test]
async fn edited_articles_are_reindexed() {
    let app = TestApp::spawn_logged_in().await;
    let feed = with_feed(&app, "/f.xml", &[item("1", "Draft", "<p>teh typo</p>")]).await;
    app.serve(
        "/f.xml",
        RSS,
        rss(&[item("1", "Draft", "<p>the fixed text</p>")]),
    )
    .await;

    app.post_form(&format!("{feed}/refresh"), &[]).await;

    assert!(search(&app, "teh").await.texts(".result").is_empty());
    assert_eq!(
        search(&app, "fixed").await.texts(".result .title"),
        ["Draft"]
    );
}

#[tokio::test]
async fn unsubscribed_feeds_vanish_from_results() {
    let app = TestApp::spawn_logged_in().await;
    let feed = with_feed(&app, "/f.xml", &[item("1", "Ephemeral quokka", "x")]).await;

    app.post_form(&format!("{feed}/unsubscribe"), &[]).await;

    assert!(search(&app, "quokka").await.texts(".result").is_empty());
}

#[tokio::test]
async fn query_syntax_characters_do_not_break_search() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(&app, "/f.xml", &[item("1", "C++ \"quoted\" (stuff)", "x")]).await;

    for q in [
        r#""unbalanced"#,
        "AND",
        "a OR",
        "(",
        "*",
        "NEAR(",
        "c++",
        "col:umn",
        "-x",
    ] {
        let res = app.get(&format!("/search?q={}", urlencode(q))).await;
        assert_eq!(res.status(), 200, "query {q:?}");
    }
    assert_eq!(
        search(&app, "\"quoted").await.texts(".result .title"),
        ["C++ \"quoted\" (stuff)"]
    );
}

#[tokio::test]
async fn every_word_must_match() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(
        &app,
        "/f.xml",
        &[
            item("1", "Red apples", "x"),
            item("2", "Green apples", "x"),
            item("3", "Red cars", "x"),
        ],
    )
    .await;

    assert_eq!(
        search(&app, "red apples").await.texts(".result .title"),
        ["Red apples"]
    );
}

#[tokio::test]
async fn title_matches_rank_above_body_matches() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(
        &app,
        "/f.xml",
        &[
            item(
                "1",
                "Unrelated heading",
                "<p>A long piece that mentions walrus once among many other words here.</p>",
            ),
            item("2", "Walrus facts", "<p>Some body text.</p>"),
        ],
    )
    .await;

    assert_eq!(
        search(&app, "walrus").await.texts(".result .title"),
        ["Walrus facts", "Unrelated heading"]
    );
}

#[tokio::test]
async fn results_are_paginated() {
    let app = TestApp::spawn_logged_in().await;
    let items: Vec<String> = (1..=60)
        .map(|n| item(&n.to_string(), &format!("Pelican {n}"), "x"))
        .collect();
    with_feed(&app, "/f.xml", &items).await;

    let first = search(&app, "pelican").await;
    let second = app.page(&first.link("More results")).await;

    assert_eq!(first.texts(".result").len(), 50);
    assert_eq!(second.texts(".result").len(), 10);
}

#[tokio::test]
async fn an_empty_query_shows_no_results() {
    let app = TestApp::spawn_logged_in().await;
    with_feed(&app, "/f.xml", &[item("1", "Anything", "x")]).await;

    assert!(search(&app, "   ").await.texts(".result").is_empty());
}
