//! Read and write OPML subscription lists.

use std::fmt::Write as _;

use roxmltree::{Document, Node, ParsingOptions};

use crate::epub::escape;

#[derive(Debug, thiserror::Error)]
#[error("This file is not an OPML subscription list.")]
pub struct NotOpml;

/// A feed listed in an OPML file.
#[derive(Debug, Clone)]
pub struct OpmlFeed {
    pub url: String,
    pub title: Option<String>,
    pub site_url: Option<String>,
    /// Nearest enclosing outline, else the first `category` segment.
    pub folder: Option<String>,
}

pub fn parse(xml: &str) -> Result<Vec<OpmlFeed>, NotOpml> {
    let options = ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = Document::parse_with_options(xml, options).map_err(|_| NotOpml)?;
    let root = doc.root_element();
    if !root.has_tag_name("opml") {
        return Err(NotOpml);
    }
    let body = root
        .children()
        .find(|n| n.has_tag_name("body"))
        .ok_or(NotOpml)?;
    let mut feeds = Vec::new();
    collect(body, None, &mut feeds);
    Ok(feeds)
}

fn collect(parent: Node, folder: Option<&str>, feeds: &mut Vec<OpmlFeed>) {
    for outline in parent.children().filter(|n| n.has_tag_name("outline")) {
        let label = attr(outline, "text").or_else(|| attr(outline, "title"));
        match attr(outline, "xmlUrl") {
            Some(url) => feeds.push(OpmlFeed {
                url,
                title: attr(outline, "title").or_else(|| attr(outline, "text")),
                site_url: attr(outline, "htmlUrl"),
                folder: folder
                    .map(str::to_owned)
                    .or_else(|| attr(outline, "category").and_then(|c| first_category(&c))),
            }),
            None => collect(outline, label.as_deref().or(folder), feeds),
        }
    }
}

fn attr(node: Node, name: &str) -> Option<String> {
    node.attribute(name)
        .map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|v| !v.is_empty())
}

/// `category="/News/World,Tech"` → `News`.
fn first_category(category: &str) -> Option<String> {
    category
        .split(',')
        .flat_map(|c| c.split('/'))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_owned)
}

/// A Feed to export, with the name the owner sees.
pub struct ExportFeed {
    pub url: String,
    pub title: String,
    pub site_url: Option<String>,
}

/// Render Folders (in order) with their Feeds, then unfiled Feeds.
pub fn render(
    folders: &[(String, Vec<ExportFeed>)],
    unfiled: &[ExportFeed],
    created: &str,
) -> String {
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
<head><title>rss-reader subscriptions</title><dateCreated>{}</dateCreated></head>
<body>
"#,
        escape(created)
    );
    for (name, feeds) in folders {
        let name = escape(name);
        let _ = writeln!(out, r#"<outline text="{name}" title="{name}">"#);
        feeds.iter().for_each(|f| write_feed(&mut out, f, "  "));
        out.push_str("</outline>\n");
    }
    unfiled.iter().for_each(|f| write_feed(&mut out, f, ""));
    out.push_str("</body>\n</opml>\n");
    out
}

fn write_feed(out: &mut String, feed: &ExportFeed, indent: &str) {
    let title = escape(&feed.title);
    let _ = write!(
        out,
        r#"{indent}<outline type="rss" text="{title}" title="{title}" xmlUrl="{}""#,
        escape(&feed.url)
    );
    if let Some(site) = &feed.site_url {
        let _ = write!(out, r#" htmlUrl="{}""#, escape(site));
    }
    out.push_str("/>\n");
}
