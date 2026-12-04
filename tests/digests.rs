//! Digests: one EPUB bundling several Articles, as a frozen snapshot.

mod common;

use std::io::{Cursor, Read};

use chrono::Duration;
use common::TestApp;
use roxmltree::{Document, Node};

const ATOM: &str = "http://www.w3.org/2005/Atom";
const ACQUISITION: &str = "http://opds-spec.org/acquisition/open-access";

async fn app_with_size(size: u32) -> TestApp {
    let app = TestApp::spawn_with(|c| c.digest_size = size).await;
    app.set_password("correct horse battery").await;
    app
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

fn href(entry: Node, rel: &str) -> Option<String> {
    entry
        .children()
        .find(|n| n.has_tag_name((ATOM, "link")) && n.attribute("rel") == Some(rel))
        .and_then(|n| n.attribute("href"))
        .map(str::to_owned)
}

/// href of the entry titled `wanted` in the catalog at `path`.
async fn entry_href(app: &TestApp, path: &str, wanted: &str, rel: &str) -> String {
    let xml = app.opds(path).await;
    let doc = Document::parse(&xml).unwrap();
    let entry = entries(&doc)
        .into_iter()
        .find(|e| title(*e) == wanted)
        .unwrap_or_else(|| {
            panic!(
                "{wanted} not in {path}: {:?}",
                entries(&doc).into_iter().map(title).collect::<Vec<_>>()
            )
        });
    href(entry, rel).unwrap_or_else(|| panic!("{wanted} has no {rel}"))
}

async fn titles(app: &TestApp, path: &str) -> Vec<String> {
    let xml = app.opds(path).await;
    let doc = Document::parse(&xml).unwrap();
    entries(&doc).into_iter().map(title).collect()
}

struct Digest {
    file_name: String,
    zip: zip::ZipArchive<Cursor<Vec<u8>>>,
}

impl Digest {
    fn file(&mut self, name: &str) -> String {
        let mut s = String::new();
        self.zip
            .by_name(name)
            .unwrap_or_else(|_| panic!("{name}"))
            .read_to_string(&mut s)
            .unwrap();
        s
    }

    /// The table of contents as (depth, title), in reading order.
    fn toc(&mut self) -> Vec<(usize, String)> {
        let nav = self.file("OEBPS/nav.xhtml");
        let options = roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        };
        let doc = Document::parse_with_options(&nav, options).unwrap();
        let toc = doc
            .descendants()
            .find(|n| n.has_tag_name("nav") && n.attributes().any(|a| a.value() == "toc"))
            .expect("toc nav");
        toc.descendants()
            .filter(|n| n.has_tag_name("a"))
            .map(|a| {
                let depth = a.ancestors().filter(|n| n.has_tag_name("ol")).count();
                (depth, a.text().unwrap_or_default().trim().to_owned())
            })
            .collect()
    }

    fn article_titles(&mut self) -> Vec<String> {
        self.toc()
            .into_iter()
            .filter(|(d, _)| *d == 2)
            .map(|(_, t)| t)
            .collect()
    }
}

async fn download(app: &TestApp, path: &str) -> Digest {
    let res = app.opds_raw(path, Some("correct horse battery")).await;
    assert_eq!(res.status(), 200, "GET {path}");
    assert_eq!(res.headers()["content-type"], "application/epub+zip");
    let file_name = res.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .to_owned();
    let bytes = res.bytes().await.unwrap().to_vec();
    Digest {
        file_name,
        zip: zip::ZipArchive::new(Cursor::new(bytes)).unwrap(),
    }
}

async fn create(app: &TestApp, scope_title: &str) -> Digest {
    let path = entry_href(app, "/opds/digests", scope_title, ACQUISITION).await;
    download(app, &path).await
}

fn rss(title: &str, items: &[(&str, &str)]) -> String {
    let items: String = items
        .iter()
        .map(|(t, date)| format!("<item><guid>{title}{t}</guid><title>{t}</title><pubDate>{date}</pubDate><description>Body of {t}.</description></item>"))
        .collect();
    format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>{title}</title>{items}</channel></rss>"#
    )
}

const D1: &str = "Mon, 05 Jan 2026 10:00:00 GMT";
const D2: &str = "Tue, 06 Jan 2026 10:00:00 GMT";
const D3: &str = "Wed, 07 Jan 2026 10:00:00 GMT";
const D4: &str = "Thu, 08 Jan 2026 10:00:00 GMT";
const D5: &str = "Fri, 09 Jan 2026 10:00:00 GMT";

async fn two_feeds(app: &TestApp) {
    app.serve_also(
        "/a.xml",
        "application/rss+xml",
        rss("Alpha", &[("A old", D1), ("A new", D4)]),
    )
    .await;
    app.serve_also(
        "/b.xml",
        "application/rss+xml",
        rss("Beta", &[("B old", D2), ("B mid", D3), ("B new", D5)]),
    )
    .await;
    app.subscribe(&app.upstream_url("/a.xml")).await;
    app.subscribe(&app.upstream_url("/b.xml")).await;
}

#[tokio::test]
async fn the_digests_section_offers_every_scope() {
    let app = TestApp::spawn_logged_in().await;
    two_feeds(&app).await;
    app.post_form("/folders", &[("name", "Box")]).await;

    let offered = titles(&app, "/opds/digests").await;

    assert_eq!(
        offered,
        [
            "New Digest: All unread",
            "New Digest: Starred",
            "New Digest: Box",
            "New Digest: Alpha",
            "New Digest: Beta",
            "Previous Digests"
        ]
    );
    assert!(titles(&app, "/opds").await.contains(&"Digests".to_owned()));
}

#[tokio::test]
async fn a_digest_holds_the_newest_unread_articles_grouped_by_feed_oldest_first() {
    let app = app_with_size(4).await;
    two_feeds(&app).await; // newest four: B new, A new, B mid, B old

    let mut digest = create(&app, "New Digest: All unread").await;

    assert_eq!(
        digest.toc(),
        [
            (1, "Alpha".to_owned()),
            (2, "A new".to_owned()),
            (1, "Beta".to_owned()),
            (2, "B old".to_owned()),
            (2, "B mid".to_owned()),
            (2, "B new".to_owned()),
        ]
    );
}

#[tokio::test]
async fn the_default_size_is_fifty() {
    let app = TestApp::spawn_logged_in().await;
    let titles_owned: Vec<String> = (1..=55).map(|n| format!("Post {n}")).collect();
    let refs: Vec<&str> = titles_owned.iter().map(String::as_str).collect();
    app.feed_with("/f.xml", "Many", &refs).await;

    let mut digest = create(&app, "New Digest: All unread").await;

    assert_eq!(digest.article_titles().len(), 50);
}

#[tokio::test]
async fn chapters_contain_the_articles() {
    let app = TestApp::spawn_logged_in().await;
    two_feeds(&app).await;

    let mut digest = create(&app, "New Digest: Alpha").await;

    let names: Vec<String> = (0..digest.zip.len())
        .map(|i| digest.zip.by_index(i).unwrap().name().unwrap().into_owned())
        .collect();
    let chapters: String = names
        .iter()
        .filter(|n| n.ends_with(".xhtml") && !n.ends_with("nav.xhtml"))
        .map(|n| digest.file(n))
        .collect();
    assert!(chapters.contains("Body of A old."));
    assert!(chapters.contains("Body of A new."));
    assert!(!chapters.contains("Body of B"));
}

#[tokio::test]
async fn the_file_name_includes_scope_and_date() {
    let app = TestApp::spawn_logged_in().await;
    two_feeds(&app).await;

    let digest = create(&app, "New Digest: All unread").await;

    assert!(
        digest.file_name.contains("digest-all-unread-2026-01-01-"),
        "{}",
        digest.file_name
    );
}

#[tokio::test]
async fn creating_and_downloading_a_digest_marks_nothing_read() {
    let app = TestApp::spawn_logged_in().await;
    two_feeds(&app).await;

    create(&app, "New Digest: All unread").await;

    assert_eq!(app.page("/").await.texts(".article").len(), 5);
}

#[tokio::test]
async fn later_articles_never_join_an_existing_digest() {
    let app = TestApp::spawn_logged_in().await;
    app.serve_also(
        "/a.xml",
        "application/rss+xml",
        rss("Alpha", &[("Before", D1)]),
    )
    .await;
    let res = app.subscribe(&app.upstream_url("/a.xml")).await;
    let feed = common::location(&res).to_owned();
    create(&app, "New Digest: All unread").await;
    app.serve(
        "/a.xml",
        "application/rss+xml",
        rss("Alpha", &[("Before", D1), ("After", D2)]),
    )
    .await;
    app.post_form(&format!("{feed}/refresh"), &[]).await;

    let previous = entry_href(&app, "/opds/digests", "Previous Digests", "subsection").await;
    let digest_page = entry_href(&app, &previous, "All unread · 2026-01-01", "subsection").await;
    let again = entry_href(&app, &digest_page, "Download", ACQUISITION).await;
    let mut digest = download(&app, &again).await;

    assert_eq!(digest.article_titles(), ["Before"]);
}

#[tokio::test]
async fn mark_all_read_marks_exactly_the_digests_articles() {
    let app = app_with_size(2).await;
    two_feeds(&app).await; // digest: B new, A new
    create(&app, "New Digest: All unread").await;
    let previous = entry_href(&app, "/opds/digests", "Previous Digests", "subsection").await;
    let digest_page = entry_href(&app, &previous, "All unread · 2026-01-01", "subsection").await;
    let mark = entry_href(&app, &digest_page, "Mark all Read", "subsection").await;

    app.opds(&mark).await;
    app.opds(&mark).await; // idempotent

    let mut unread = app.page("/").await.texts(".article .title");
    unread.sort();
    assert_eq!(unread, ["A old", "B mid", "B old"]);
}

#[tokio::test]
async fn folder_feed_and_starred_scopes_work() {
    let app = TestApp::spawn_logged_in().await;
    two_feeds(&app).await;
    let beta = app.page("/").await.link("Beta");
    app.post_form("/folders", &[("name", "Box")]).await;
    let folder = app
        .page("/folders")
        .await
        .link("Box")
        .trim_start_matches("/folders/")
        .to_owned();
    app.post_form(
        &format!("{beta}/settings"),
        &[("title", ""), ("folder", &folder), ("interval", "")],
    )
    .await;
    let starred = app.page("/").await.link("A old");
    app.submit(&app.page(&starred).await, "form.star").await;

    assert_eq!(
        create(&app, "New Digest: Box").await.article_titles(),
        ["B old", "B mid", "B new"]
    );
    assert_eq!(
        create(&app, "New Digest: Alpha").await.article_titles(),
        ["A old", "A new"]
    );
    assert_eq!(
        create(&app, "New Digest: Starred").await.article_titles(),
        ["A old"]
    );
}

#[tokio::test]
async fn digests_whose_articles_are_all_gone_are_pruned() {
    let app = TestApp::spawn_with(|c| c.retention_days = 10).await;
    app.set_password("correct horse battery").await;
    app.feed_with("/f.xml", "Feed", &["Ephemeral"]).await;
    create(&app, "New Digest: All unread").await;
    app.open_article(&app.page("/").await.link("Ephemeral"))
        .await;

    app.advance(Duration::days(11)).await;

    let previous = entry_href(&app, "/opds/digests", "Previous Digests", "subsection").await;
    assert!(titles(&app, &previous).await.is_empty());
}

#[tokio::test]
async fn two_digests_of_the_same_scope_on_the_same_day_get_different_names() {
    let app = TestApp::spawn_logged_in().await;
    two_feeds(&app).await;

    let first = create(&app, "New Digest: All unread").await;
    let second = create(&app, "New Digest: All unread").await;

    assert_ne!(first.file_name, second.file_name);
    assert!(
        second.file_name.contains("digest-all-unread-2026-01-01"),
        "{}",
        second.file_name
    );
}
