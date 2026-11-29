//! Extracted Content: full text recovered from Article pages.

mod common;

use std::io::{Cursor, Read};
use std::time::Duration as StdDuration;

use chrono::Duration;
use common::TestApp;
use wiremock::matchers::path;
use wiremock::{Mock, ResponseTemplate};

const SUMMARY: &str = "A short teaser about the brontosaurus.";

fn page(body: &str) -> String {
    format!(
        r#"<!doctype html><html><head><title>Post</title></head><body>
<nav>Home | About | Archive | Contact</nav>
<article><h1>Post</h1>{body}</article>
<footer>Copyright footer text</footer></body></html>"#
    )
}

fn long_story() -> String {
    let para = "<p>The brontosaurus lived in the late Jurassic and spent its days eating ferns \
                in vast herds across the floodplains, which is why palaeontologists find so many \
                of its bones together in quarries today.</p>";
    format!(
        "{}<p>Unique word: xylophonist.</p><script>steal()</script>",
        para.repeat(6)
    )
}

/// Subscribe to a feed whose Articles link to `/posts/N` on the mock
/// upstream. With `extract`, extraction is switched on before any Article
/// arrives (subscribe while empty, enable, then publish and refresh).
async fn feed(app: &TestApp, extract: bool, titles: &[&str]) -> String {
    let publish = |titles: &[&str]| items_feed(app, titles);
    let first = if extract {
        publish(&[])
    } else {
        publish(titles)
    };
    app.serve_also("/feed.xml", "application/rss+xml", first)
        .await;
    let res = app.subscribe(&app.upstream_url("/feed.xml")).await;
    let feed = common::location(&res).to_owned();
    if extract {
        app.post_form(
            &format!("{feed}/settings"),
            &[
                ("title", ""),
                ("folder", ""),
                ("interval", ""),
                ("extract", "on"),
            ],
        )
        .await;
        // Higher priority than the empty feed mounted above.
        Mock::given(path("/feed.xml"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(publish(titles), "application/rss+xml"),
            )
            .with_priority(1)
            .mount(&app.upstream)
            .await;
        app.post_form(&format!("{feed}/refresh"), &[]).await;
    }
    feed
}

fn items_feed(app: &TestApp, titles: &[&str]) -> String {
    let items: String = titles
        .iter()
        .enumerate()
        .map(|(i, t)| {
            format!(
                "<item><guid>{t}</guid><title>{t}</title><link>{}</link><description>{SUMMARY}</description></item>",
                app.upstream_url(&format!("/posts/{}", i + 1))
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Dinos</title>{items}</channel></rss>"#
    )
}

async fn serve_page(app: &TestApp, at: &str, response: ResponseTemplate) {
    Mock::given(path(at))
        .respond_with(response)
        .mount(&app.upstream)
        .await;
}

fn html(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "text/html; charset=utf-8")
}

async fn article_page(app: &TestApp, title: &str) -> common::Page {
    let href = app.page("/").await.link(title);
    app.page(&href).await
}

#[tokio::test]
async fn with_extraction_on_new_articles_get_the_full_text() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;

    feed(&app, true, &["Bronto"]).await;

    let body = article_page(&app, "Bronto").await.text(".article-body");
    assert!(body.contains("late Jurassic"), "{body}");
    assert!(
        !body.contains("Copyright footer"),
        "boilerplate removed: {body}"
    );
}

#[tokio::test]
async fn extraction_is_off_by_default() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;

    feed(&app, false, &["Bronto"]).await;

    assert!(app.upstream_requests("/posts/1").await.is_empty());
    assert_eq!(
        article_page(&app, "Bronto").await.text(".article-body"),
        SUMMARY
    );
}

#[tokio::test]
async fn switching_extraction_on_does_not_reextract_existing_articles() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;
    let feed = feed(&app, false, &["Bronto"]).await;

    app.post_form(
        &format!("{feed}/settings"),
        &[
            ("title", ""),
            ("folder", ""),
            ("interval", ""),
            ("extract", "on"),
        ],
    )
    .await;
    app.post_form(&format!("{feed}/refresh"), &[]).await;

    assert!(app.upstream_requests("/posts/1").await.is_empty());
}

#[tokio::test]
async fn extraction_is_attempted_once_not_on_every_poll() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;
    feed(&app, true, &["Bronto"]).await;

    app.advance(Duration::minutes(31)).await;
    app.advance(Duration::minutes(31)).await;

    assert_eq!(app.upstream_requests("/posts/1").await.len(), 1);
}

#[tokio::test]
async fn a_failed_extraction_falls_back_to_feed_content_and_says_why() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", ResponseTemplate::new(404)).await;

    feed(&app, true, &["Bronto"]).await;

    let article = article_page(&app, "Bronto").await;
    assert_eq!(article.text(".article-body"), SUMMARY);
    assert!(article.text(".extraction-error").contains("404"));
}

#[tokio::test]
async fn a_paywall_stub_counts_as_a_failure() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page("<p>Subscribe to read.</p>"))).await;

    feed(&app, true, &["Bronto"]).await;

    let article = article_page(&app, "Bronto").await;
    assert_eq!(article.text(".article-body"), SUMMARY);
    assert!(!article.text(".extraction-error").is_empty());
}

#[tokio::test]
async fn a_timeout_counts_as_a_failure() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(
        &app,
        "/posts/1",
        html(page(&long_story())).set_delay(StdDuration::from_millis(1500)),
    )
    .await;

    feed(&app, true, &["Bronto"]).await;

    let article = article_page(&app, "Bronto").await;
    assert_eq!(article.text(".article-body"), SUMMARY);
    assert!(!article.text(".extraction-error").is_empty());
}

#[tokio::test]
async fn a_non_html_response_counts_as_a_failure() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(
        &app,
        "/posts/1",
        ResponseTemplate::new(200).set_body_raw("%PDF-1.7", "application/pdf"),
    )
    .await;

    feed(&app, true, &["Bronto"]).await;

    let error = article_page(&app, "Bronto").await.text(".extraction-error");
    assert!(error.contains("application/pdf"), "{error}");
}

#[tokio::test]
async fn re_extract_retries_after_a_failure() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", ResponseTemplate::new(503)).await;
    feed(&app, true, &["Bronto"]).await;
    app.upstream.reset().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;
    let article = article_page(&app, "Bronto").await;

    app.submit(&article, "form.re-extract").await;

    let article = article_page(&app, "Bronto").await;
    assert!(article.text(".article-body").contains("late Jurassic"));
    assert!(article.texts(".extraction-error").is_empty());
}

#[tokio::test]
async fn extracted_html_is_sanitised() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;

    feed(&app, true, &["Bronto"]).await;

    assert!(
        !article_page(&app, "Bronto")
            .await
            .html(".article-body")
            .contains("script")
    );
}

#[tokio::test]
async fn search_covers_extracted_content() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;

    feed(&app, true, &["Bronto"]).await;

    assert_eq!(
        app.page("/search?q=xylophonist")
            .await
            .texts(".result .title"),
        ["Bronto"]
    );
}

#[tokio::test]
async fn epubs_use_extracted_content() {
    let app = TestApp::spawn_logged_in().await;
    serve_page(&app, "/posts/1", html(page(&long_story()))).await;
    feed(&app, true, &["Bronto"]).await;
    let xml = app.opds("/opds/unread").await;
    let epub_path = xml
        .split("href=\"")
        .map(|s| s.split('"').next().unwrap())
        .find(|h| h.ends_with(".epub"))
        .unwrap()
        .to_owned();

    let bytes = app
        .opds_raw(&epub_path, Some("correct horse battery"))
        .await
        .bytes()
        .await
        .unwrap();

    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut chapter = String::new();
    zip.by_name("OEBPS/article.xhtml")
        .unwrap()
        .read_to_string(&mut chapter)
        .unwrap();
    assert!(chapter.contains("xylophonist"));
}
