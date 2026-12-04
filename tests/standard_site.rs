//! standard.site Publications (AT Protocol) followed as Feeds.

mod common;

use chrono::Duration;
use common::{Page, TestApp, location};
use serde_json::json;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

const DID: &str = "did:plc:alice123";
const PUB_URI: &str = "at://did:plc:alice123/site.standard.publication/blog";

fn json_response(body: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

/// Mount the identity documents and the Publication record for alice.
async fn alice(app: &TestApp, site_url: &str) {
    let pds = app.upstream.uri();
    Mock::given(path(format!("/{DID}")))
        .respond_with(json_response(json!({
            "id": DID,
            "service": [{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": pds}]
        })))
        .mount(&app.upstream)
        .await;
    Mock::given(path("/xrpc/com.atproto.identity.resolveHandle"))
        .and(query_param("handle", "alice.example"))
        .respond_with(json_response(json!({"did": DID})))
        .mount(&app.upstream)
        .await;
    let publication = json!({
        "$type": "site.standard.publication",
        "name": "Alice Writes",
        "url": site_url,
        "description": "Essays"
    });
    Mock::given(path("/xrpc/com.atproto.repo.getRecord"))
        .and(query_param("repo", DID))
        .and(query_param("collection", "site.standard.publication"))
        .and(query_param("rkey", "blog"))
        .respond_with(json_response(
            json!({"uri": PUB_URI, "cid": "c1", "value": publication}),
        ))
        .mount(&app.upstream)
        .await;
    Mock::given(path("/xrpc/com.atproto.repo.listRecords"))
        .and(query_param("collection", "site.standard.publication"))
        .respond_with(json_response(
            json!({"records": [{"uri": PUB_URI, "cid": "c1", "value": publication}]}),
        ))
        .mount(&app.upstream)
        .await;
}

fn doc(rkey: &str, title: &str, path: Option<&str>, text: &str) -> serde_json::Value {
    let mut value = json!({
        "$type": "site.standard.document",
        "site": PUB_URI,
        "title": title,
        "publishedAt": "2026-01-05T10:00:00.000Z",
        "textContent": text,
    });
    if let Some(p) = path {
        value["path"] = json!(p);
    }
    json!({"uri": format!("at://{DID}/site.standard.document/{rkey}"), "cid": format!("c-{rkey}"), "value": value})
}

/// Serve the documents as a single page.
async fn documents(app: &TestApp, records: Vec<serde_json::Value>) {
    serve_documents(app, records, 2).await;
}

/// Replace previously served documents (a higher-priority mock wins).
async fn documents_now(app: &TestApp, records: Vec<serde_json::Value>) {
    serve_documents(app, records, 1).await;
}

async fn serve_documents(app: &TestApp, records: Vec<serde_json::Value>, priority: u8) {
    Mock::given(path("/xrpc/com.atproto.repo.listRecords"))
        .and(query_param("collection", "site.standard.document"))
        .and(query_param_is_missing("cursor"))
        .respond_with(json_response(json!({"records": records})))
        .with_priority(priority)
        .mount(&app.upstream)
        .await;
}

/// A fresh instance whose AT Protocol identity lookups go to its mock
/// upstream (which also plays the PDS).
async fn new_app() -> TestApp {
    let app = TestApp::spawn_with_upstream(|config, upstream| {
        config.plc_directory_url = upstream.to_owned();
        config.handle_resolver_url = upstream.to_owned();
    })
    .await;
    app.set_password("correct horse battery").await;
    app
}

#[tokio::test]
async fn a_publication_can_be_added_by_at_uri() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    documents(
        &app,
        vec![doc(
            "d1",
            "On Gardens",
            Some("/gardens"),
            "Gardens are good.",
        )],
    )
    .await;

    let res = app.subscribe(PUB_URI).await;

    assert!(location(&res).starts_with("/feeds/"), "{:?}", res.status());
    let home = app.page("/").await;
    assert_eq!(home.texts(".feed .title"), ["Alice Writes"]);
    let article = app.page(&home.link("On Gardens")).await;
    assert_eq!(article.text(".article-body"), "Gardens are good.");
    assert_eq!(
        article.attrs("a.original", "href"),
        ["https://alice.example/gardens"]
    );
}

#[tokio::test]
async fn a_publication_can_be_added_by_handle() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    documents(&app, vec![doc("d1", "Hello", Some("/hello"), "Hi.")]).await;

    let res = app.subscribe("@alice.example").await;

    assert!(location(&res).starts_with("/feeds/"));
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Alice Writes"]);
}

#[tokio::test]
async fn a_site_advertising_only_a_publication_is_discovered() {
    let app = new_app().await;
    let site = app.upstream_url("/");
    alice(&app, site.trim_end_matches('/')).await;
    documents(&app, vec![doc("d1", "Found", Some("/found"), "Text.")]).await;
    app.serve_also(
        "/",
        "text/html",
        "<html><head><title>Alice</title></head><body>Hi</body></html>",
    )
    .await;
    app.serve_also(
        "/.well-known/site.standard.publication",
        "text/plain",
        PUB_URI,
    )
    .await;

    let res = app.subscribe(&site).await;

    assert!(location(&res).starts_with("/feeds/"));
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Alice Writes"]);
}

#[tokio::test]
async fn a_site_with_rss_and_a_publication_offers_both_with_rss_first() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    app.serve_also(
        "/",
        "text/html",
        r#"<html><head><link rel="alternate" type="application/rss+xml" title="RSS" href="/rss.xml"></head></html>"#,
    )
    .await;
    app.serve_also(
        "/.well-known/site.standard.publication",
        "text/plain",
        format!("{PUB_URI}\n"),
    )
    .await;

    let res = app.subscribe(&app.upstream_url("/")).await;

    assert_eq!(res.status(), 200);
    let choice = Page::new(&res.text().await.unwrap());
    assert_eq!(
        choice.attrs("input[name=url]", "value"),
        [app.upstream_url("/rss.xml"), PUB_URI.to_owned()]
    );
    assert_eq!(
        choice.attrs("input[name=url][checked]", "value"),
        [app.upstream_url("/rss.xml")]
    );
}

#[tokio::test]
async fn polling_adds_updates_in_place_and_ignores_other_publications() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    documents(&app, vec![doc("d1", "First", Some("/first"), "v1")]).await;
    app.subscribe(PUB_URI).await;
    let first = app.page("/").await.link("First");
    app.open_article(&first).await;
    let mut other = doc("x1", "Elsewhere", Some("/x"), "nope");
    other["value"]["site"] = json!(format!("at://{DID}/site.standard.publication/other"));
    documents_now(
        &app,
        vec![
            doc("d1", "First", Some("/first"), "v2"),
            doc("d2", "Second", Some("/second"), "new"),
            other,
        ],
    )
    .await;

    app.advance(Duration::minutes(31)).await;

    let home = app.page("/").await;
    assert_eq!(
        home.texts(".article .title"),
        ["Second"],
        "First stays Read; Elsewhere ignored"
    );
    assert_eq!(app.page(&first).await.text(".article-body"), "v2");
}

#[tokio::test]
async fn list_records_pagination_is_followed() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    Mock::given(path("/xrpc/com.atproto.repo.listRecords"))
        .and(query_param("collection", "site.standard.document"))
        .and(query_param_is_missing("cursor"))
        .respond_with(json_response(
            json!({"records": [doc("d1", "Page one", Some("/1"), "a")], "cursor": "next1"}),
        ))
        .mount(&app.upstream)
        .await;
    Mock::given(path("/xrpc/com.atproto.repo.listRecords"))
        .and(query_param("collection", "site.standard.document"))
        .and(query_param("cursor", "next1"))
        .respond_with(json_response(
            json!({"records": [doc("d2", "Page two", Some("/2"), "b")]}),
        ))
        .mount(&app.upstream)
        .await;

    app.subscribe(PUB_URI).await;

    let mut titles = app.page("/").await.texts(".article .title");
    titles.sort();
    assert_eq!(titles, ["Page one", "Page two"]);
}

#[tokio::test]
async fn canonical_links_join_url_and_path_with_one_slash() {
    let app = new_app().await;
    alice(&app, "https://alice.example/blog/").await;
    documents(
        &app,
        vec![
            doc("d1", "Slashed", Some("/post"), "a"),
            doc("d2", "Bare", Some("other"), "b"),
            doc("d3", "Pathless", None, "c"),
        ],
    )
    .await;

    app.subscribe(PUB_URI).await;

    let home = app.page("/").await;
    assert_eq!(
        original(&app, &home, "Slashed").await,
        ["https://alice.example/blog/post"]
    );
    assert_eq!(
        original(&app, &home, "Bare").await,
        ["https://alice.example/blog/other"]
    );
    assert!(original(&app, &home, "Pathless").await.is_empty());
}

async fn original(app: &TestApp, list: &Page, title: &str) -> Vec<String> {
    app.page(&list.link(title))
        .await
        .attrs("a.original", "href")
}

#[tokio::test]
async fn publications_extract_full_text_by_default_when_documents_have_a_link() {
    let app = new_app().await;
    let site = app.upstream_url("/site");
    alice(&app, &site).await;
    let story = "<p>The full essay text, which is considerably longer than the plain text summary, \
                 goes on about gardens, soil, worms, compost, and the joy of tomatoes in August. \
                 It keeps going for a while so that it clearly beats the teaser in length and is \
                 recognisably the real article rather than a stub or a paywall notice.</p>";
    Mock::given(method("GET"))
        .and(path("/site/essay"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!("<html><body><article><h1>Essay</h1>{story}{story}</article></body></html>"),
            "text/html",
        ))
        .mount(&app.upstream)
        .await;
    documents(
        &app,
        vec![
            doc("d1", "Essay", Some("/essay"), "Short plain text."),
            doc("d2", "No path", None, "Only text."),
        ],
    )
    .await;

    app.subscribe(PUB_URI).await;

    let home = app.page("/").await;
    let essay = app.page(&home.link("Essay")).await;
    assert!(essay.text(".article-body").contains("joy of tomatoes"));
    let pathless = app.page(&home.link("No path")).await;
    assert_eq!(pathless.text(".article-body"), "Only text.");
    assert!(
        pathless.texts(".extraction-error").is_empty(),
        "no link: extraction not attempted"
    );
}

#[tokio::test]
async fn publications_round_trip_through_opml() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    documents(&app, vec![doc("d1", "Kept", Some("/kept"), "Text.")]).await;
    let res = app.subscribe(PUB_URI).await;
    let feed = location(&res).to_owned();
    app.post_form("/folders", &[("name", "AT")]).await;
    let folder = app
        .page("/folders")
        .await
        .link("AT")
        .trim_start_matches("/folders/")
        .to_owned();
    app.post_form(
        &format!("{feed}/settings"),
        &[("title", ""), ("folder", &folder), ("interval", "")],
    )
    .await;
    let exported = app.get("/opml/export").await.text().await.unwrap();
    assert!(exported.contains(PUB_URI), "{exported}");

    let fresh = new_app().await;
    alice(&fresh, "https://alice.example").await;
    documents(&fresh, vec![doc("d1", "Kept", Some("/kept"), "Text.")]).await;
    let report = fresh
        .post_file("/opml/import", "file", "subs.opml", &exported)
        .await;
    assert_eq!(
        Page::new(&report.text().await.unwrap()).text(".added-count"),
        "1"
    );
    fresh.advance(Duration::minutes(1)).await;

    let home = fresh.page("/").await;
    assert_eq!(home.texts(".folder .feed .title"), ["Alice Writes"]);
    assert_eq!(home.texts(".article .title"), ["Kept"]);
    let feed = home.link("Alice Writes");
    let settings = fresh.page(&format!("{feed}/settings")).await;
    assert_eq!(
        settings.attrs("input[name=title]", "value"),
        [""],
        "outline name equal to the Publication's is not a local name"
    );
}

#[tokio::test]
async fn opml_rejects_at_uris_that_are_not_publications() {
    let app = new_app().await;
    let opml = format!(
        r#"<?xml version="1.0"?><opml version="2.0"><body>
<outline type="rss" text="A post" xmlUrl="at://{DID}/app.bsky.feed.post/abc"/></body></opml>"#
    );

    let report = app
        .post_file("/opml/import", "file", "subs.opml", &opml)
        .await;

    assert_eq!(
        Page::new(&report.text().await.unwrap()).text(".failed-count"),
        "1"
    );
}

#[tokio::test]
async fn a_bare_domain_that_is_not_a_website_is_tried_as_a_handle() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    documents(&app, vec![doc("d1", "Via handle", Some("/h"), "x")]).await;

    let res = app.subscribe("alice.example").await;

    assert!(location(&res).starts_with("/feeds/"), "{}", res.status());
    assert_eq!(app.page("/").await.texts(".feed .title"), ["Alice Writes"]);
}

#[tokio::test]
async fn a_publications_description_and_format_are_shown() {
    let app = new_app().await;
    alice(&app, "https://alice.example").await;
    documents(&app, vec![]).await;

    let feed = location(&app.subscribe(PUB_URI).await).to_owned();

    let page = app.page(&feed).await;
    assert_eq!(page.text(".feed-description"), "Essays");
    assert_eq!(page.text(".feed-format"), "standard.site");
}
