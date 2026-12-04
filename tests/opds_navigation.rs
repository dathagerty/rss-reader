//! Browsing the OPDS catalog: Starred, Folders → Feeds, search, covers.

mod common;

use std::io::Cursor;

use common::TestApp;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use roxmltree::{Document, Node};
use wiremock::matchers::path;
use wiremock::{Mock, ResponseTemplate};

const ATOM: &str = "http://www.w3.org/2005/Atom";
const ACQUISITION: &str = "http://opds-spec.org/acquisition/open-access";
const IMAGE: &str = "http://opds-spec.org/image";

struct Feed<'a>(Document<'a>);

impl<'a> Feed<'a> {
    fn entries(&self) -> Vec<Node<'_, 'a>> {
        self.0
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((ATOM, "entry")))
            .collect()
    }

    fn titles(&self) -> Vec<String> {
        self.entries().into_iter().map(title).collect()
    }

    /// href of the entry titled `wanted`'s link with `rel`.
    fn entry_href(&self, wanted: &str, rel: &str) -> String {
        let entry = self
            .entries()
            .into_iter()
            .find(|e| title(*e) == wanted)
            .unwrap_or_else(|| panic!("entry {wanted}"));
        link(entry, rel).unwrap_or_else(|| panic!("{wanted} has no {rel} link"))
    }

    fn feed_links(&self, rel: &str) -> Vec<(String, String)> {
        self.0
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((ATOM, "link")) && n.attribute("rel") == Some(rel))
            .map(|n| {
                (
                    n.attribute("type").unwrap_or_default().to_owned(),
                    n.attribute("href").unwrap().to_owned(),
                )
            })
            .collect()
    }
}

fn title(entry: Node) -> String {
    entry
        .children()
        .find(|n| n.has_tag_name((ATOM, "title")))
        .and_then(|n| n.text())
        .unwrap_or_default()
        .to_owned()
}

fn link(entry: Node, rel: &str) -> Option<String> {
    entry
        .children()
        .find(|n| n.has_tag_name((ATOM, "link")) && n.attribute("rel") == Some(rel))
        .and_then(|n| n.attribute("href"))
        .map(str::to_owned)
}

macro_rules! catalog {
    ($app:expr, $path:expr) => {{
        let xml = $app.opds(&$path).await;
        Box::leak(xml.into_boxed_str())
    }};
}

fn parse(xml: &str) -> Feed<'_> {
    Feed(Document::parse(xml).expect("catalog is XML"))
}

async fn star(app: &TestApp, title: &str) {
    let href = app.page("/").await.link(title);
    app.submit(&app.page(&href).await, "form.star").await;
}

async fn read(app: &TestApp, title: &str) {
    let href = app.page("/").await.link(title);
    app.open_article(&href).await;
}

#[tokio::test]
async fn the_root_offers_every_section() {
    let app = TestApp::spawn_logged_in().await;

    let root = parse(catalog!(app, "/opds"));

    assert_eq!(
        root.titles(),
        ["Unread", "Starred", "Folders", "Digests", "Mark read"]
    );
}

#[tokio::test]
async fn starred_lists_starred_articles_read_or_not() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with("/f.xml", "Feed", &["Kept unread", "Kept read", "Plain"])
        .await;
    star(&app, "Kept unread").await;
    star(&app, "Kept read").await;
    read(&app, "Kept read").await;

    let starred = parse(catalog!(app, "/opds/starred"));

    let mut titles = starred.titles();
    titles.sort();
    assert_eq!(titles, ["Kept read", "Kept unread"]);
    assert!(
        starred
            .entry_href("Kept read", ACQUISITION)
            .ends_with(".epub")
    );
}

#[tokio::test]
async fn folders_lead_to_feeds_and_their_unread_articles() {
    let app = TestApp::spawn_logged_in().await;
    let tech = app
        .feed_with("/tech.xml", "Tech Feed", &["Chips", "Seen"])
        .await;
    app.feed_with("/misc.xml", "Misc Feed", &["Odds"]).await;
    app.post_form("/folders", &[("name", "Tech")]).await;
    let folder = app
        .page("/folders")
        .await
        .link("Tech")
        .trim_start_matches("/folders/")
        .to_owned();
    app.post_form(
        &format!("{tech}/settings"),
        &[("title", ""), ("folder", &folder), ("interval", "")],
    )
    .await;
    read(&app, "Seen").await;

    let folders = parse(catalog!(app, "/opds/folders"));
    assert_eq!(folders.titles(), ["Tech", "Unfiled"]);
    let in_tech = parse(catalog!(app, folders.entry_href("Tech", "subsection")));
    assert_eq!(in_tech.titles(), ["Tech Feed"]);
    let feed = parse(catalog!(app, in_tech.entry_href("Tech Feed", "subsection")));
    assert_eq!(feed.titles(), ["Chips"], "Read Articles are hidden");
    assert!(feed.entry_href("Chips", ACQUISITION).ends_with(".epub"));
    let unfiled = parse(catalog!(app, folders.entry_href("Unfiled", "subsection")));
    assert_eq!(unfiled.titles(), ["Misc Feed"]);
}

#[tokio::test]
async fn catalog_feeds_advertise_search_both_ways() {
    let app = TestApp::spawn_logged_in().await;

    let root = parse(catalog!(app, "/opds"));

    let search = root.feed_links("search");
    assert!(
        search
            .iter()
            .any(|(t, h)| t.contains("opensearchdescription") && h == "/opds/search.xml")
    );
    assert!(
        search
            .iter()
            .any(|(t, h)| t.contains("atom+xml") && h.contains("{searchTerms}"))
    );
    let description = app.opds("/opds/search.xml").await;
    let doc = Document::parse(&description).unwrap();
    let url = doc.descendants().find(|n| n.has_tag_name("Url")).unwrap();
    assert!(url.attribute("template").unwrap().contains("{searchTerms}"));
}

#[tokio::test]
async fn search_returns_matching_unread_or_starred_articles() {
    let app = TestApp::spawn_logged_in().await;
    app.feed_with(
        "/f.xml",
        "Feed",
        &["Walrus unread", "Walrus read", "Walrus starred", "Penguin"],
    )
    .await;
    read(&app, "Walrus read").await;
    star(&app, "Walrus starred").await;
    read(&app, "Walrus starred").await;

    let results = parse(catalog!(app, "/opds/search?q=walrus"));

    let mut titles = results.titles();
    titles.sort();
    assert_eq!(titles, ["Walrus starred", "Walrus unread"]);
    assert!(
        results
            .entry_href("Walrus unread", ACQUISITION)
            .ends_with(".epub")
    );
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let img = RgbImage::from_pixel(width, height, Rgb([10, 120, 220]));
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img)
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[tokio::test]
async fn entries_use_the_feed_icon_as_a_cover() {
    let app = TestApp::spawn_logged_in().await;
    Mock::given(path("/icon.png"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(png(64, 64), "image/png"))
        .mount(&app.upstream)
        .await;
    app.serve_also(
        "/iconic.xml",
        "application/rss+xml",
        format!(
            r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Iconic</title>
<image><url>{}</url><title>Iconic</title><link>https://iconic.example</link></image>
<item><guid>1</guid><title>With cover</title></item></channel></rss>"#,
            app.upstream_url("/icon.png")
        ),
    )
    .await;
    app.subscribe(&app.upstream_url("/iconic.xml")).await;
    app.feed_with("/plain.xml", "Plain", &["No cover"]).await;

    let unread = parse(catalog!(app, "/opds/unread"));

    let cover = unread.entry_href("With cover", IMAGE);
    let res = app.opds_raw(&cover, Some("correct horse battery")).await;
    assert_eq!(res.status(), 200);
    let bytes = res.bytes().await.unwrap();
    assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::Jpeg);
    let entry = unread
        .entries()
        .into_iter()
        .find(|e| title(*e) == "No cover")
        .unwrap();
    assert!(link(entry, IMAGE).is_none());
}

#[tokio::test]
async fn every_catalog_page_is_well_formed_opds() {
    let app = TestApp::spawn_logged_in().await;
    // Escaped in the fixture; the catalog must escape them again.
    app.feed_with(
        "/f.xml",
        "Feed &amp; &lt;Friends&gt;",
        &["A \"quoted\" &amp; &lt;odd&gt; title"],
    )
    .await;
    star(&app, "A \"quoted\" & <odd> title").await;

    for path in [
        "/opds",
        "/opds/unread",
        "/opds/starred",
        "/opds/folders",
        "/opds/folders/unfiled",
        "/opds/search?q=quoted",
        "/opds/mark-read",
    ] {
        let xml = app.opds(path).await;
        let doc = Document::parse(&xml).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(doc.root_element().has_tag_name((ATOM, "feed")), "{path}");
    }
}
