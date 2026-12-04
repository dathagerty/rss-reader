//! Find the feeds a web page advertises.

use scraper::{Html, Selector};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum FeedFormat {
    Rss,
    Atom,
    Json,
    /// A standard.site Publication (the URL is its at:// URI).
    StandardSite,
}

impl FeedFormat {
    fn from_mime(mime: &str) -> Option<FeedFormat> {
        match mime.split(';').next()?.trim().to_ascii_lowercase().as_str() {
            "application/rss+xml" => Some(FeedFormat::Rss),
            "application/atom+xml" => Some(FeedFormat::Atom),
            "application/feed+json" | "application/json" => Some(FeedFormat::Json),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            FeedFormat::Rss => "RSS",
            FeedFormat::Atom => "Atom",
            FeedFormat::Json => "JSON Feed",
            FeedFormat::StandardSite => "standard.site",
        }
    }
}

/// A feed found on a page, not yet subscribed to.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub url: String,
    pub title: Option<String>,
    pub format: FeedFormat,
}

/// Feeds advertised with `<link rel="alternate">` in `html`, resolved against
/// `page_url`, without duplicates, RSS first (the default choice).
pub fn feed_links(html: &str, page_url: &str) -> Vec<Candidate> {
    let Ok(base) = Url::parse(page_url) else {
        return Vec::new();
    };
    let doc = Html::parse_document(html);
    let selector = Selector::parse("link[rel][type][href]").unwrap();
    let mut found: Vec<Candidate> = Vec::new();
    for link in doc.select(&selector) {
        let el = link.value();
        let is_alternate = el.attr("rel").is_some_and(|rel| {
            rel.split_ascii_whitespace()
                .any(|r| r.eq_ignore_ascii_case("alternate"))
        });
        let Some(format) = el.attr("type").and_then(FeedFormat::from_mime) else {
            continue;
        };
        let Some(url) = el.attr("href").and_then(|h| base.join(h.trim()).ok()) else {
            continue;
        };
        if !is_alternate || !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let url = url.to_string();
        if found.iter().any(|c| c.url == url) {
            continue;
        }
        found.push(Candidate {
            url,
            title: el
                .attr("title")
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned),
            format,
        });
    }
    found.sort_by(|a, b| a.format.cmp(&b.format));
    found
}
