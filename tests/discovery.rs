//! Subscribing by pasting any URL: the server finds the feeds.

mod common;

use common::{TestApp, location};

const RSS_BODY: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Found Blog</title>
<item><guid>1</guid><title>Found post</title></item></channel></rss>"#;
const ATOM_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom"><title>Found Atom</title><id>urn:f</id>
<updated>2026-01-06T10:00:00Z</updated></feed>"#;

fn page(head: &str) -> String {
    format!("<!doctype html><html><head><title>Site</title>{head}</head><body>Hi</body></html>")
}

#[tokio::test]
async fn a_page_advertising_one_feed_subscribes_to_it() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/blog/",
        "text/html",
        page(r#"<link rel="alternate" type="application/rss+xml" title="Posts" href="/blog/feed.xml">"#),
    )
    .await;
    app.serve_also("/blog/feed.xml", "application/rss+xml", RSS_BODY)
        .await;

    let res = app.subscribe(&app.upstream_url("/blog/")).await;

    assert!(location(&res).starts_with("/feeds/"));
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Found Blog"]);
}

#[tokio::test]
async fn a_page_advertising_several_feeds_offers_a_choice_with_rss_preselected() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/",
        "text/html",
        page(
            r#"<link rel="alternate" type="application/atom+xml" title="Atom" href="/atom.xml">
               <link rel="alternate" type="application/feed+json" title="JSON" href="/feed.json">
               <link rel="alternate" type="application/rss+xml" title="RSS" href="/rss.xml">"#,
        ),
    )
    .await;

    let res = app.subscribe(&app.upstream_url("/")).await;

    assert_eq!(res.status(), 200);
    let choice = common::Page::new(&res.text().await.unwrap());
    assert_eq!(
        choice.texts(".candidate .candidate-title"),
        ["RSS", "Atom", "JSON"]
    );
    assert_eq!(
        choice.attrs("input[name=url][checked]", "value"),
        [app.upstream_url("/rss.xml")]
    );
    assert!(
        app.page("/").await.texts(".feed").is_empty(),
        "nothing subscribed yet"
    );
}

#[tokio::test]
async fn picking_a_candidate_subscribes_to_it() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/",
        "text/html",
        page(
            r#"<link rel="alternate" type="application/rss+xml" title="RSS" href="/rss.xml">
               <link rel="alternate" type="application/atom+xml" title="Atom" href="/atom.xml">"#,
        ),
    )
    .await;
    app.serve_also("/atom.xml", "application/atom+xml", ATOM_BODY)
        .await;
    let res = app.subscribe(&app.upstream_url("/")).await;
    let choice = common::Page::new(&res.text().await.unwrap());
    let atom = choice
        .attrs("input[name=url]", "value")
        .into_iter()
        .find(|u| u.ends_with("/atom.xml"))
        .unwrap();

    let res = app.subscribe(&atom).await;

    assert!(location(&res).starts_with("/feeds/"));
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Found Atom"]);
}

#[tokio::test]
async fn relative_and_duplicate_feed_links_are_resolved_and_merged() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/section/page.html",
        "text/html",
        page(
            r#"<link rel="alternate" type="application/rss+xml" title="A" href="feed.xml">
               <link rel="alternate" type="application/rss+xml" title="A again" href="/section/feed.xml">
               <link rel="alternate" type="application/atom+xml" title="B" href="../atom.xml">"#,
        ),
    )
    .await;

    let res = app.subscribe(&app.upstream_url("/section/page.html")).await;

    let choice = common::Page::new(&res.text().await.unwrap());
    assert_eq!(
        choice.attrs("input[name=url]", "value"),
        [
            app.upstream_url("/section/feed.xml"),
            app.upstream_url("/atom.xml")
        ]
    );
}

#[tokio::test]
async fn a_page_without_feeds_says_so() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/",
        "text/html",
        page(r#"<link rel="stylesheet" href="/style.css"><link rel="alternate" hreflang="fr" href="/fr/">"#),
    )
    .await;

    let res = app.subscribe(&app.upstream_url("/")).await;

    assert_eq!(res.status(), 422);
    let error = common::Page::new(&res.text().await.unwrap()).text(".error");
    assert!(error.to_lowercase().contains("no feeds"), "{error}");
}

#[tokio::test]
async fn a_site_address_without_a_scheme_is_tried_over_https_only() {
    let app = TestApp::spawn_logged_in().await;
    app.serve(
        "/blog/",
        "text/html",
        page(r#"<link rel="alternate" type="application/rss+xml" title="Posts" href="/blog/feed.xml">"#),
    )
    .await;
    app.serve_also("/blog/feed.xml", "application/rss+xml", RSS_BODY)
        .await;
    // The mock only speaks plain HTTP: the https attempt fails and there is
    // no silent downgrade to http.
    let bare = app
        .upstream_url("/blog/")
        .trim_start_matches("http://")
        .to_owned();

    let res = app.subscribe(&bare).await;

    assert_eq!(res.status(), 422);
    let error = common::Page::new(&res.text().await.unwrap()).text(".error");
    assert!(error.contains(&format!("https://{bare}")), "{error}");
    assert!(app.page("/").await.texts(".feed").is_empty());
}

#[tokio::test]
async fn when_neither_a_site_nor_a_handle_works_the_error_says_so() {
    let app =
        TestApp::spawn_with_upstream(|c, upstream| c.handle_resolver_url = upstream.to_owned())
            .await;
    app.set_password("correct horse battery").await;

    let res = app.subscribe("nothing-here.invalid").await;

    assert_eq!(res.status(), 422);
    let error = common::Page::new(&res.text().await.unwrap())
        .text(".error")
        .to_lowercase();
    assert!(
        error.contains("website") && error.contains("handle"),
        "{error}"
    );
}
