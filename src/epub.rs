//! Build EPUBs from Articles for e-readers.

use std::collections::HashMap;
use std::fmt::Write as _;

use ego_tree::NodeRef;
use epub_builder::{EpubBuilder, EpubContent, EpubVersion, ReferenceType, ZipLibrary};
use scraper::{Html, Node};

use crate::core::Article;

const STYLESHEET: &str = "body { margin: 0 0.5em; line-height: 1.4; }
.article-header { margin-bottom: 1.5em; }
.article-header p { margin: 0.2em 0; font-size: 0.85em; }
img { max-width: 100%; }
pre { white-space: pre-wrap; }";

/// An image prepared for the device, replacing `src` in the content.
pub struct Image {
    /// The `src` as it appears in the Article content.
    pub src: String,
    /// Path inside the EPUB, relative to the chapter.
    pub path: String,
    pub jpeg: Vec<u8>,
}

/// `src` of every image in an HTML fragment, in document order.
pub fn image_sources(html: &str) -> Vec<String> {
    let fragment = Html::parse_fragment(html);
    let selector = scraper::Selector::parse("img[src]").unwrap();
    fragment
        .select(&selector)
        .filter_map(|img| img.value().attr("src"))
        .filter(|src| src.starts_with("http://") || src.starts_with("https://"))
        .map(str::to_owned)
        .collect()
}

/// A one-chapter EPUB 3 of `article`: a header block (title, Feed, author,
/// date, original link) followed by its best available content, with
/// `images` embedded in place of their originals (others are dropped).
pub fn article(article: &Article, images: &[Image]) -> anyhow::Result<Vec<u8>> {
    let mut builder = EpubBuilder::new(ZipLibrary::new().map_err(epub_err)?).map_err(epub_err)?;
    builder.epub_version(EpubVersion::V30);
    builder.set_title(article.title.clone());
    builder.add_author(
        article
            .author
            .clone()
            .unwrap_or_else(|| article.feed_title.clone()),
    );
    builder.set_generator("rss-reader");
    if let Some(date) = article.published_at {
        builder.set_publication_date(date);
    }
    builder
        .stylesheet(STYLESHEET.as_bytes())
        .map_err(epub_err)?;
    for image in images {
        builder
            .add_resource(&image.path, image.jpeg.as_slice(), "image/jpeg")
            .map_err(epub_err)?;
    }
    let local: HashMap<&str, &str> = images
        .iter()
        .map(|i| (i.src.as_str(), i.path.as_str()))
        .collect();
    let chapter = chapter_xhtml(article, &local);
    builder
        .add_content(
            EpubContent::new("article.xhtml", chapter.as_bytes())
                .title(article.title.clone())
                .reftype(ReferenceType::Text),
        )
        .map_err(epub_err)?;
    let mut out = Vec::new();
    builder.generate(&mut out).map_err(epub_err)?;
    Ok(out)
}

/// The file name of an Article's EPUB: readable, stable, and unique (the id
/// separates recurring titles).
pub fn article_file_name(title: &str, id: i64) -> String {
    format!("{}-{id}.epub", file_stem(title))
}

/// Human-readable, stable file name (without extension) for an Article.
pub fn file_stem(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 60 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "article".to_owned()
    } else {
        slug.to_owned()
    }
}

fn chapter_xhtml(article: &Article, images: &HashMap<&str, &str>) -> String {
    let mut meta = vec![escape(&article.feed_title)];
    if let Some(author) = &article.author {
        meta.push(escape(author));
    }
    if let Some(date) = article.published_at {
        meta.push(date.format("%Y-%m-%d").to_string());
    }
    let original = article
        .link
        .as_deref()
        .map(|l| {
            format!(
                r#"<p><a class="original" href="{0}">{0}</a></p>"#,
                escape(l)
            )
        })
        .unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><meta charset="UTF-8"/><title>{title}</title><link rel="stylesheet" type="text/css" href="stylesheet.css"/></head>
<body>
<header class="article-header"><h1>{title}</h1><p>{meta}</p>{original}</header>
<div class="article-body">{body}</div>
</body>
</html>"#,
        title = escape(&article.title),
        meta = meta.join(" · "),
        body = html_to_xhtml(article.content(), images),
    )
}

/// Re-serialise an (already sanitised) HTML fragment as well-formed XHTML.
/// Images found in `images` point at their embedded copy; others are dropped.
pub fn html_to_xhtml(html: &str, images: &HashMap<&str, &str>) -> String {
    let fragment = Html::parse_fragment(html);
    let mut out = String::new();
    for child in fragment.root_element().children() {
        write_node(&mut out, child, images);
    }
    out
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];
const DROPPED: &[&str] = &["img", "picture", "source", "script", "style"];

fn write_node(out: &mut String, node: NodeRef<'_, Node>, images: &HashMap<&str, &str>) {
    match node.value() {
        Node::Text(text) => out.push_str(&escape(text)),
        Node::Element(el) if el.name() == "img" => {
            if let Some(local) = el.attr("src").and_then(|src| images.get(src)) {
                let alt = el.attr("alt").unwrap_or_default();
                let _ = write!(
                    out,
                    r#"<img src="{}" alt="{}"/>"#,
                    escape(local),
                    escape(alt)
                );
            }
        }
        Node::Element(el) => {
            let name = el.name();
            if DROPPED.contains(&name) || !is_xml_name(name) {
                // Unknown or unwanted element: keep its text, drop the tag.
                if !DROPPED.contains(&name) {
                    node.children().for_each(|c| write_node(out, c, images));
                }
                return;
            }
            out.push('<');
            out.push_str(name);
            for (attr, value) in el.attrs() {
                if is_xml_name(attr) && !attr.contains(':') {
                    let _ = write!(out, r#" {attr}="{}""#, escape(value));
                }
            }
            if VOID.contains(&name) {
                out.push_str("/>");
                return;
            }
            out.push('>');
            node.children().for_each(|c| write_node(out, c, images));
            let _ = write!(out, "</{name}>");
        }
        _ => {}
    }
}

fn is_xml_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

/// Escape text for XML content and double-quoted attributes.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Characters not allowed in XML 1.0.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn epub_err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!("building EPUB: {e}")
}

/// A Digest EPUB: `chapters` must be grouped by Feed. Each Feed gets a
/// section page (table-of-contents level 1) followed by its Articles as
/// chapters (level 2), each with its own embedded images.
pub fn digest(title: &str, chapters: &[(Article, Vec<Image>)]) -> anyhow::Result<Vec<u8>> {
    let mut builder = EpubBuilder::new(ZipLibrary::new().map_err(epub_err)?).map_err(epub_err)?;
    builder.epub_version(EpubVersion::V30);
    builder.set_title(title);
    builder.add_author("rss-reader");
    builder.set_generator("rss-reader");
    builder
        .stylesheet(STYLESHEET.as_bytes())
        .map_err(epub_err)?;

    let mut current_feed: Option<i64> = None;
    let mut section = 0;
    for (n, (article, images)) in chapters.iter().enumerate() {
        if current_feed != Some(article.feed_id) {
            current_feed = Some(article.feed_id);
            section += 1;
            let page = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><meta charset="UTF-8"/><title>{0}</title><link rel="stylesheet" type="text/css" href="stylesheet.css"/></head>
<body><section class="feed-section"><h1>{0}</h1></section></body>
</html>"#,
                escape(&article.feed_title)
            );
            builder
                .add_content(
                    EpubContent::new(format!("feed-{section}.xhtml"), page.as_bytes())
                        .title(article.feed_title.clone())
                        .level(1),
                )
                .map_err(epub_err)?;
        }
        for image in images {
            builder
                .add_resource(&image.path, image.jpeg.as_slice(), "image/jpeg")
                .map_err(epub_err)?;
        }
        let local: HashMap<&str, &str> = images
            .iter()
            .map(|i| (i.src.as_str(), i.path.as_str()))
            .collect();
        let chapter = chapter_xhtml(article, &local);
        builder
            .add_content(
                EpubContent::new(format!("article-{}.xhtml", n + 1), chapter.as_bytes())
                    .title(article.title.clone())
                    .level(2)
                    .reftype(ReferenceType::Text),
            )
            .map_err(epub_err)?;
    }
    let mut out = Vec::new();
    builder.generate(&mut out).map_err(epub_err)?;
    Ok(out)
}
