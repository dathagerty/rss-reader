//! Marking Articles Read from the e-reader through OPDS links (ADR 0003).

mod common;

use chrono::Duration;
use common::TestApp;
use roxmltree::{Document, Node};

const ATOM: &str = "http://www.w3.org/2005/Atom";
const ACQUISITION: &str = "http://opds-spec.org/acquisition/open-access";

async fn with_articles(app: &TestApp, titles: &[&str]) {
    app.feed_with("/f.xml", "Feed", titles).await;
}

fn entries<'a>(doc: &'a Document<'a>) -> Vec<Node<'a, 'a>> {
    doc.root_element()
        .children()
        .filter(|n| n.has_tag_name((ATOM, "entry")))
        .collect()
}

fn title(entry: Node) -> String {
    entry
        .children()
        .find(|n| n.has_tag_name((ATOM, "title")))
        .and_then(|n| n.text())
        .unwrap_or_default()
        .to_owned()
}

fn link<'a>(entry: Node<'a, 'a>, rel_contains: &str) -> Option<Node<'a, 'a>> {
    entry.children().find(|n| {
        n.has_tag_name((ATOM, "link"))
            && n.attribute("rel").is_some_and(|r| r.contains(rel_contains))
    })
}

/// Download the EPUB of the unread Article titled `wanted`, paging through
/// the Unread feed as an e-reader would.
async fn download(app: &TestApp, wanted: &str) {
    let mut page = "/opds/unread".to_owned();
    let href = loop {
        let xml = app.opds(&page).await;
        let doc = Document::parse(&xml).unwrap();
        if let Some(entry) = entries(&doc).into_iter().find(|e| title(*e) == wanted) {
            break link(entry, ACQUISITION)
                .unwrap()
                .attribute("href")
                .unwrap()
                .to_owned();
        }
        page = link(doc.root_element(), "next")
            .unwrap_or_else(|| panic!("{wanted} not in Unread"))
            .attribute("href")
            .unwrap()
            .to_owned();
    };
    let res = app.opds_raw(&href, Some("correct horse battery")).await;
    assert_eq!(res.status(), 200);
}

async fn mark_read_list(app: &TestApp) -> Vec<String> {
    let xml = app.opds("/opds/mark-read").await;
    let doc = Document::parse(&xml).unwrap();
    entries(&doc).into_iter().map(title).collect()
}

async fn mark_read_href(app: &TestApp, wanted: &str) -> String {
    let xml = app.opds("/opds/mark-read").await;
    let doc = Document::parse(&xml).unwrap();
    let entry = entries(&doc)
        .into_iter()
        .find(|e| title(*e) == wanted)
        .unwrap();
    link(entry, "subsection")
        .unwrap()
        .attribute("href")
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn the_root_offers_a_mark_read_list() {
    let app = TestApp::spawn_logged_in().await;

    let xml = app.opds("/opds").await;
    let doc = Document::parse(&xml).unwrap();

    let entry = entries(&doc)
        .into_iter()
        .find(|e| title(*e) == "Mark read")
        .expect("Mark read entry");
    assert_eq!(
        link(entry, "subsection").unwrap().attribute("href"),
        Some("/opds/mark-read")
    );
}

#[tokio::test]
async fn downloaded_unread_articles_are_listed_newest_download_first() {
    let app = TestApp::spawn_logged_in().await;
    with_articles(&app, &["First", "Second", "Never downloaded"]).await;
    download(&app, "First").await;
    app.clock.advance(Duration::minutes(1));
    download(&app, "Second").await;

    assert_eq!(mark_read_list(&app).await, ["Second", "First"]);
}

#[tokio::test]
async fn downloading_again_moves_an_article_to_the_top() {
    let app = TestApp::spawn_logged_in().await;
    with_articles(&app, &["First", "Second"]).await;
    download(&app, "First").await;
    app.clock.advance(Duration::minutes(1));
    download(&app, "Second").await;
    app.clock.advance(Duration::minutes(1));
    download(&app, "First").await;

    assert_eq!(mark_read_list(&app).await, ["First", "Second"]);
}

#[tokio::test]
async fn following_a_mark_read_link_marks_it_read_and_returns_the_list() {
    let app = TestApp::spawn_logged_in().await;
    with_articles(&app, &["Done", "Not yet"]).await;
    download(&app, "Done").await;
    download(&app, "Not yet").await;
    let href = mark_read_href(&app, "Done").await;

    let xml = app.opds(&href).await;

    let doc = Document::parse(&xml).unwrap();
    assert_eq!(
        entries(&doc).into_iter().map(title).collect::<Vec<_>>(),
        ["Not yet"]
    );
    assert_eq!(app.page("/").await.texts(".article .title"), ["Not yet"]);
}

#[tokio::test]
async fn following_the_same_link_twice_is_harmless() {
    let app = TestApp::spawn_logged_in().await;
    with_articles(&app, &["Done"]).await;
    download(&app, "Done").await;
    let href = mark_read_href(&app, "Done").await;

    app.opds(&href).await;
    app.opds(&href).await;

    assert!(app.page("/").await.texts(".article").is_empty());
}

#[tokio::test]
async fn articles_read_elsewhere_drop_off_the_list() {
    let app = TestApp::spawn_logged_in().await;
    with_articles(&app, &["Read on the web"]).await;
    download(&app, "Read on the web").await;

    app.open_article(&app.page("/").await.link("Read on the web"))
        .await;

    assert!(mark_read_list(&app).await.is_empty());
}

#[tokio::test]
async fn mark_read_entries_are_navigation_links_not_downloads() {
    let app = TestApp::spawn_logged_in().await;
    with_articles(&app, &["Done"]).await;
    download(&app, "Done").await;

    let xml = app.opds("/opds/mark-read").await;

    let doc = Document::parse(&xml).unwrap();
    let entry = entries(&doc)[0];
    assert!(link(entry, ACQUISITION).is_none());
    assert!(
        link(entry, "subsection")
            .unwrap()
            .attribute("type")
            .unwrap()
            .contains("application/atom+xml")
    );
}

#[tokio::test]
async fn mark_read_links_require_auth() {
    let app = TestApp::spawn_logged_in().await;
    with_articles(&app, &["Done"]).await;
    download(&app, "Done").await;
    let href = mark_read_href(&app, "Done").await;

    assert_eq!(app.opds_raw(&href, None).await.status(), 401);
    assert_eq!(app.page("/").await.texts(".article .title"), ["Done"]);
}

#[tokio::test]
async fn the_mark_read_list_is_paginated() {
    let app = TestApp::spawn_logged_in().await;
    let titles: Vec<String> = (1..=55).map(|n| format!("Post {n}")).collect();
    let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
    with_articles(&app, &refs).await;
    for t in &titles {
        download(&app, t).await;
    }

    let xml = app.opds("/opds/mark-read").await;
    let doc = Document::parse(&xml).unwrap();
    let next = link(doc.root_element(), "next")
        .unwrap()
        .attribute("href")
        .unwrap()
        .to_owned();
    let second = app.opds(&next).await;

    assert_eq!(entries(&doc).len(), 50);
    assert_eq!(entries(&Document::parse(&second).unwrap()).len(), 5);
}
