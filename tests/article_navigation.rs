//! Moving between Articles from the Article page (j/k, next/previous).

mod common;

use common::{Page, TestApp};

const D1: &str = "Mon, 05 Jan 2026 10:00:00 GMT";
const D2: &str = "Tue, 06 Jan 2026 10:00:00 GMT";
const D3: &str = "Wed, 07 Jan 2026 10:00:00 GMT";

fn rss(title: &str, items: &[(&str, &str)]) -> String {
    let items: String = items
        .iter()
        .map(|(t, d)| {
            format!("<item><guid>{title}{t}</guid><title>{t}</title><pubDate>{d}</pubDate></item>")
        })
        .collect();
    format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>{title}</title>{items}</channel></rss>"#
    )
}

async fn setup(app: &TestApp) {
    app.serve_also(
        "/a.xml",
        "application/rss+xml",
        rss("Alpha", &[("A old", D1), ("A new", D3)]),
    )
    .await;
    app.serve_also(
        "/b.xml",
        "application/rss+xml",
        rss("Beta", &[("B mid", D2)]),
    )
    .await;
    app.subscribe(&app.upstream_url("/a.xml")).await;
    app.subscribe(&app.upstream_url("/b.xml")).await;
}

/// Titles of the previous and next Articles linked from an Article page.
async fn neighbours(app: &TestApp, page: &Page) -> (Option<String>, Option<String>) {
    let title_at = |rel: &str| page.attrs(&format!("a[rel={rel}]"), "href").pop();
    let mut out = Vec::new();
    for rel in ["prev", "next"] {
        out.push(match title_at(rel) {
            Some(href) => Some(app.page(&href).await.text("h1")),
            None => None,
        });
    }
    (out[0].clone(), out[1].clone())
}

#[tokio::test]
async fn from_the_unread_list_next_is_older_and_previous_is_newer() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await; // unread order: A new, B mid, A old

    let middle = app.page(&app.page("/").await.link("B mid")).await;

    assert_eq!(
        neighbours(&app, &middle).await,
        (Some("A new".into()), Some("A old".into()))
    );
}

#[tokio::test]
async fn from_a_feed_page_navigation_stays_in_that_feed() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await;
    let alpha = app.page("/").await.link("Alpha");

    let newest = app.page(&app.page(&alpha).await.link("A new")).await;

    assert_eq!(
        neighbours(&app, &newest).await,
        (None, Some("A old".into()))
    );
}

#[tokio::test]
async fn from_the_starred_list_navigation_stays_in_starred() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await;
    for title in ["A new", "A old"] {
        let href = app.page("/").await.link(title);
        app.submit(&app.page(&href).await, "form.star").await;
    }

    let first = app.page(&app.page("/starred").await.link("A new")).await;

    assert_eq!(neighbours(&app, &first).await, (None, Some("A old".into())));
}

#[tokio::test]
async fn from_search_results_navigation_follows_the_results() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await;

    let results = app.page("/search?q=old+OR+mid").await; // every word must match: none
    assert!(results.texts(".result").is_empty());
    let results = app.page("/search?q=a").await; // matches "A new", "A old"
    let first_title = results.texts(".result .title")[0].clone();
    let first = app.page(&results.link(&first_title)).await;

    let (prev, next) = neighbours(&app, &first).await;
    assert_eq!(prev, None);
    assert!(next.is_some_and(|t| t.starts_with("A ") && t != first_title));
}

#[tokio::test]
async fn without_a_context_the_unread_list_is_used() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await;
    let href = app.page("/").await.link("B mid");
    let bare = href.split('?').next().unwrap().to_owned();

    let page = app.page(&bare).await;

    assert_eq!(
        neighbours(&app, &page).await,
        (Some("A new".into()), Some("A old".into()))
    );
}

#[tokio::test]
async fn reading_in_sequence_marks_each_article_read_as_it_is_opened() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await;
    let first = app.open_article(&app.page("/").await.link("A new")).await;

    let next = first.attrs("a[rel=next]", "href").pop().unwrap();
    app.open_article(&next).await;

    assert_eq!(app.page("/").await.texts(".article .title"), ["A old"]);
}

#[tokio::test]
async fn previous_returns_to_the_article_just_read_in_the_unread_list() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await;
    let first = app.open_article(&app.page("/").await.link("A new")).await; // now Read
    let second_href = first.attrs("a[rel=next]", "href").pop().unwrap();

    let second = app.open_article(&second_href).await;

    let back = second
        .attrs("a[rel=prev]", "href")
        .pop()
        .expect("a way back");
    assert_eq!(app.page(&back).await.text("h1"), "A new");
}

#[tokio::test]
async fn from_a_folder_navigation_skips_read_articles_like_the_folder_list() {
    let app = TestApp::spawn_logged_in().await;
    setup(&app).await;
    let alpha = app.page("/").await.link("Alpha");
    app.post_form("/folders", &[("name", "Box")]).await;
    let folder = app.page("/folders").await.link("Box");
    let folder_id = folder.trim_start_matches("/folders/").to_owned();
    app.post_form(
        &format!("{alpha}/settings"),
        &[("title", ""), ("folder", &folder_id), ("interval", "")],
    )
    .await;
    // Read "A old" elsewhere; the Folder list (unread) no longer shows it.
    app.open_article(&app.page("/").await.link("A old")).await;

    let newest = app.page(&app.page(&folder).await.link("A new")).await;

    assert_eq!(neighbours(&app, &newest).await, (None, None));
}
