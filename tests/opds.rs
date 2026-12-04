//! The OPDS catalog, as seen by an e-reader (CrossPoint, KOReader).

mod common;

use std::io::{Cursor, Read};

use common::TestApp;
use roxmltree::{Document, Node};

const ATOM: &str = "http://www.w3.org/2005/Atom";
const ACQUISITION: &str = "http://opds-spec.org/acquisition/open-access";

fn rss(items: &[String]) -> String {
    format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Paper Feed</title>{}</channel></rss>"#,
        items.concat()
    )
}

fn item(n: u32, title: &str, body: &str) -> String {
    format!(
        r#"<item><guid>{n}</guid><title>{title}</title><link>https://paper.example/{n}</link>
<author>ed@paper.example (Ed Itor)</author>
<pubDate>Mon, 05 Jan 2026 10:{:02}:00 GMT</pubDate><description><![CDATA[{body}]]></description></item>"#,
        n % 60
    )
}

async fn with_items(app: &TestApp, items: &[String]) {
    app.serve("/feed.xml", "application/rss+xml", rss(items))
        .await;
    app.subscribe(&app.upstream_url("/feed.xml")).await;
}

fn entries<'a>(doc: &'a Document<'a>) -> Vec<Node<'a, 'a>> {
    doc.root_element()
        .children()
        .filter(|n| n.has_tag_name((ATOM, "entry")))
        .collect()
}

fn child_text(node: Node, name: &str) -> String {
    node.children()
        .find(|n| n.has_tag_name((ATOM, name)))
        .and_then(|n| n.text())
        .unwrap_or_default()
        .to_owned()
}

fn links<'a>(node: Node<'a, 'a>, rel: &str) -> Vec<Node<'a, 'a>> {
    node.children()
        .filter(|n| n.has_tag_name((ATOM, "link")) && n.attribute("rel") == Some(rel))
        .collect()
}

fn href(node: Node, rel: &str) -> String {
    links(node, rel)
        .first()
        .and_then(|l| l.attribute("href"))
        .unwrap_or_else(|| panic!("no link rel={rel}"))
        .to_owned()
}

async fn download(app: &TestApp, path: &str) -> reqwest::Response {
    let res = app.opds_raw(path, Some("correct horse battery")).await;
    assert_eq!(res.status(), 200);
    res
}

struct Epub(zip::ZipArchive<Cursor<Vec<u8>>>);

impl Epub {
    fn new(bytes: Vec<u8>) -> Epub {
        Epub(zip::ZipArchive::new(Cursor::new(bytes)).expect("EPUB is a zip"))
    }

    fn file(&mut self, name: &str) -> String {
        let mut s = String::new();
        self.0
            .by_name(name)
            .unwrap_or_else(|_| panic!("{name} in EPUB"))
            .read_to_string(&mut s)
            .unwrap();
        s
    }

    /// Entry names in archive order.
    fn names(&mut self) -> Vec<String> {
        (0..self.0.len())
            .map(|i| self.0.by_index(i).unwrap().name().unwrap().into_owned())
            .collect()
    }
}

#[tokio::test]
async fn the_catalog_requires_http_basic_auth() {
    let app = TestApp::spawn_logged_in().await;

    let anonymous = app.opds_raw("/opds", None).await;
    let wrong = app.opds_raw("/opds", Some("nope")).await;

    assert_eq!(anonymous.status(), 401);
    assert!(
        anonymous.headers()["www-authenticate"]
            .to_str()
            .unwrap()
            .starts_with("Basic")
    );
    assert_eq!(wrong.status(), 401);
}

#[tokio::test]
async fn the_catalog_is_closed_before_first_run_setup() {
    let app = TestApp::spawn().await;

    assert_eq!(app.opds_raw("/opds", Some("anything")).await.status(), 401);
}

#[tokio::test]
async fn any_username_with_the_owner_password_is_accepted() {
    let app = TestApp::spawn_logged_in().await;

    let res = app.opds_raw("/opds", Some("correct horse battery")).await;

    assert_eq!(res.status(), 200);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("application/atom+xml")
    );
}

#[tokio::test]
async fn the_root_is_a_navigation_feed_leading_to_unread() {
    let app = TestApp::spawn_logged_in().await;

    let xml = app.opds("/opds").await;
    let doc = Document::parse(&xml).unwrap();

    let unread = entries(&doc)
        .into_iter()
        .find(|e| child_text(*e, "title") == "Unread")
        .expect("Unread entry");
    let link = links(unread, "subsection")[0];
    assert!(link.attribute("type").unwrap().contains("kind=acquisition"));
    assert_eq!(link.attribute("href"), Some("/opds/unread"));
}

#[tokio::test]
async fn unread_lists_unread_articles_newest_first_with_epub_acquisitions() {
    let app = TestApp::spawn_logged_in().await;
    with_items(
        &app,
        &[
            item(1, "Older", "x"),
            item(2, "Newer", "x"),
            item(3, "Seen", "x"),
        ],
    )
    .await;
    let home = app.page("/").await;
    app.open_article(&home.link("Seen")).await;

    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();

    let entries = entries(&doc);
    let titles: Vec<String> = entries.iter().map(|e| child_text(*e, "title")).collect();
    assert_eq!(titles, ["Newer", "Older"]);
    let acquisition = links(entries[0], ACQUISITION)[0];
    assert_eq!(acquisition.attribute("type"), Some("application/epub+zip"));
    assert!(acquisition.attribute("href").unwrap().ends_with(".epub"));
}

#[tokio::test]
async fn unread_is_paginated() {
    let app = TestApp::spawn_logged_in().await;
    with_items(
        &app,
        &(1..=60)
            .map(|n| item(n, &format!("Post {n}"), "x"))
            .collect::<Vec<_>>(),
    )
    .await;

    let first_xml = app.opds("/opds/unread").await;
    let first = Document::parse(&first_xml).unwrap();
    let second_xml = app.opds(&href(first.root_element(), "next")).await;
    let second = Document::parse(&second_xml).unwrap();

    assert_eq!(entries(&first).len(), 50);
    assert_eq!(entries(&second).len(), 10);
    assert!(links(first.root_element(), "previous").is_empty());
    assert_eq!(
        href(second.root_element(), "previous"),
        "/opds/unread?page=1"
    );
    assert!(links(second.root_element(), "next").is_empty());
}

#[tokio::test]
async fn an_article_downloads_as_a_valid_epub() {
    let app = TestApp::spawn_logged_in().await;
    with_items(
        &app,
        &[item(1, "Long Read", "<p>The <em>whole</em> story.</p>")],
    )
    .await;
    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();
    let path = href(entries(&doc)[0], ACQUISITION);

    let res = download(&app, &path).await;

    assert_eq!(res.headers()["content-type"], "application/epub+zip");
    let mut epub = Epub::new(res.bytes().await.unwrap().to_vec());
    assert_eq!(epub.names()[0], "mimetype");
    assert_eq!(epub.file("mimetype"), "application/epub+zip");
    assert!(epub.file("META-INF/container.xml").contains("rootfile"));
    let opf_path = epub
        .names()
        .into_iter()
        .find(|n| n.ends_with(".opf"))
        .expect("OPF");
    let opf = epub.file(&opf_path);
    Document::parse(&opf).expect("OPF is XML");
    assert!(opf.contains("Long Read"));
    assert!(
        epub.names().iter().any(|n| n.ends_with("nav.xhtml")),
        "EPUB 3 nav"
    );
}

#[tokio::test]
async fn the_epub_chapter_has_a_header_and_the_content() {
    let app = TestApp::spawn_logged_in().await;
    with_items(
        &app,
        &[item(1, "Long Read", "<p>The <em>whole</em> story.</p>")],
    )
    .await;
    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();

    let res = download(&app, &href(entries(&doc)[0], ACQUISITION)).await;

    let mut epub = Epub::new(res.bytes().await.unwrap().to_vec());
    let chapter = epub.file("OEBPS/article.xhtml");
    let page = common::Page::new(&chapter);
    assert_eq!(page.text("h1"), "Long Read");
    let header = page.text(".article-header");
    assert!(header.contains("Paper Feed"), "{header}");
    assert!(header.contains("Ed Itor"), "{header}");
    assert!(header.contains("2026-01-05"), "{header}");
    assert_eq!(
        page.attrs("a.original", "href"),
        ["https://paper.example/1"]
    );
    assert_eq!(page.text(".article-body"), "The whole story.");
}

#[tokio::test]
async fn html_quirks_still_produce_well_formed_xhtml() {
    let app = TestApp::spawn_logged_in().await;
    with_items(
        &app,
        &[item(
            1,
            "Quirks &amp; things",
            "<p>one<br>two&nbsp;three<hr><p>unclosed <b>bold</p><ul><li>a<li>b</ul>",
        )],
    )
    .await;
    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();

    let res = download(&app, &href(entries(&doc)[0], ACQUISITION)).await;

    let mut epub = Epub::new(res.bytes().await.unwrap().to_vec());
    let chapter = epub.file("OEBPS/article.xhtml");
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let parsed = Document::parse_with_options(&chapter, options);
    assert!(parsed.is_ok(), "not well-formed: {parsed:?}\n{chapter}");
}

#[tokio::test]
async fn epub_filenames_are_readable_and_stable() {
    let app = TestApp::spawn_logged_in().await;
    with_items(&app, &[item(1, "Why Ducks Float: A Treatise!", "x")]).await;
    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();
    let path = href(entries(&doc)[0], ACQUISITION);

    let first = download(&app, &path).await;
    let second = download(&app, &path).await;

    let disposition = first.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        disposition.contains("why-ducks-float-a-treatise"),
        "{disposition}"
    );
    assert!(disposition.contains(".epub"), "{disposition}");
    assert_eq!(
        disposition,
        second.headers()["content-disposition"].to_str().unwrap()
    );
    assert!(path.contains("why-ducks-float-a-treatise"), "{path}");
}

#[tokio::test]
async fn downloading_does_not_mark_the_article_read() {
    let app = TestApp::spawn_logged_in().await;
    with_items(&app, &[item(1, "Kept unread", "x")]).await;
    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();

    download(&app, &href(entries(&doc)[0], ACQUISITION)).await;

    assert_eq!(app.page("/").await.texts(".feed .unread-count"), ["1"]);
}

#[tokio::test]
async fn downloads_require_auth_too() {
    let app = TestApp::spawn_logged_in().await;
    with_items(&app, &[item(1, "Private", "x")]).await;
    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();

    let res = app
        .opds_raw(&href(entries(&doc)[0], ACQUISITION), None)
        .await;

    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn articles_with_the_same_title_get_different_file_names() {
    let app = TestApp::spawn_logged_in().await;
    with_items(
        &app,
        &[item(1, "Weekly links", "a"), item(2, "Weekly links", "b")],
    )
    .await;
    let xml = app.opds("/opds/unread").await;
    let doc = Document::parse(&xml).unwrap();
    let paths: Vec<String> = entries(&doc)
        .iter()
        .map(|e| href(*e, ACQUISITION))
        .collect();

    let first = download(&app, &paths[0]).await;
    let second = download(&app, &paths[1]).await;

    let name = |r: &reqwest::Response| {
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .to_owned()
    };
    assert_ne!(name(&first), name(&second));
    assert!(name(&first).contains("weekly-links"));
    assert_ne!(paths[0].rsplit('/').next(), paths[1].rsplit('/').next());
}
