//! Turn fetched syndication documents into Feeds and Articles.

use chrono::{DateTime, Utc};
use feed_rs::model::{Entry, Link, Text};
use sha2::{Digest, Sha256};

use crate::discover::FeedFormat;
use crate::sanitize;

#[derive(Debug, thiserror::Error)]
#[error("not a feed: {0}")]
pub struct NotAFeed(String);

pub struct ParsedFeed {
    pub title: Option<String>,
    pub description: Option<String>,
    /// "RSS", "Atom", or "JSON Feed".
    pub format: &'static str,
    pub site_url: Option<String>,
    pub icon_url: Option<String>,
    pub articles: Vec<ParsedArticle>,
}

pub struct ParsedArticle {
    pub identity_key: String,
    pub link: Option<String>,
    pub title: String,
    pub author: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    /// Sanitised HTML.
    pub content: String,
}

/// Parse RSS, Atom, or JSON Feed fetched from `url`.
pub fn syndication(body: &[u8], url: &str) -> Result<ParsedFeed, NotAFeed> {
    let feed = feed_rs::parser::Builder::new()
        .base_uri(Some(url))
        // An empty id marks "no id in the document"; identity_key() falls back.
        .id_generator(|_, _, _| String::new())
        .build()
        .parse(body)
        .map_err(|e| NotAFeed(e.to_string()))?;

    let site_url = feed
        .links
        .iter()
        .find(|l| is_alternate(l))
        .map(|l| l.href.clone());
    let icon_url = feed.icon.or(feed.logo).map(|i| i.uri);
    let format = match feed.feed_type {
        feed_rs::model::FeedType::Atom => FeedFormat::Atom,
        feed_rs::model::FeedType::JSON => FeedFormat::Json,
        _ => FeedFormat::Rss,
    }
    .label();
    let description = feed
        .description
        .as_ref()
        .map(plain)
        .filter(|d| !d.is_empty());
    let articles = feed.entries.into_iter().map(article).collect();
    Ok(ParsedFeed {
        title: feed.title.map(|t| plain(&t)).filter(|t| !t.is_empty()),
        description,
        format,
        site_url,
        icon_url,
        articles,
    })
}

fn article(entry: Entry) -> ParsedArticle {
    let link = entry
        .links
        .iter()
        .find(|l| is_alternate(l))
        .map(|l| l.href.clone());
    let title = entry.title.as_ref().map(plain).unwrap_or_default();
    let published_at = entry.published.as_ref().and_then(to_chrono);
    let updated_at = entry.updated.as_ref().and_then(to_chrono);
    let identity_key = identity_key(
        &entry.id,
        link.as_deref(),
        &title,
        published_at.or(updated_at),
    );

    let body = entry
        .content
        .as_ref()
        .and_then(|c| c.body.clone())
        .map(|html| sanitize::html(&html, link.as_deref()))
        .or_else(|| {
            entry
                .summary
                .as_ref()
                .map(|t| text_as_html(t, link.as_deref()))
        })
        .unwrap_or_default();

    ParsedArticle {
        identity_key,
        link,
        title: if title.is_empty() {
            "Untitled".into()
        } else {
            title
        },
        author: entry
            .authors
            .first()
            .and_then(|p| p.name.clone())
            .filter(|n| !n.is_empty()),
        published_at,
        updated_at,
        content: body,
    }
}

/// guid/id, else link, else a hash of title and date.
fn identity_key(id: &str, link: Option<&str>, title: &str, date: Option<DateTime<Utc>>) -> String {
    if !id.trim().is_empty() {
        return format!("id:{}", id.trim());
    }
    if let Some(link) = link {
        return format!("link:{link}");
    }
    let mut hasher = Sha256::new();
    hasher.update(title.as_bytes());
    hasher.update([0]);
    hasher.update(date.map(|d| d.to_rfc3339()).unwrap_or_default().as_bytes());
    format!("hash:{}", hex::encode(hasher.finalize()))
}

fn is_alternate(link: &Link) -> bool {
    matches!(link.rel.as_deref(), None | Some("alternate"))
}

fn text_as_html(text: &Text, base: Option<&str>) -> String {
    if is_plain(text) {
        sanitize::text_to_html(&text.content)
    } else {
        sanitize::html(&text.content, base)
    }
}

/// Titles are plain text unless the feed marks them as HTML, whose markup is dropped.
fn plain(text: &Text) -> String {
    let content = if is_plain(text) {
        text.content.clone()
    } else {
        html_unescape(&ammonia::Builder::empty().clean(&text.content).to_string())
    };
    content.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_plain(text: &Text) -> bool {
    text.content_type.essence().to_string() == "text/plain"
}

fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn to_chrono(zdt: &jiff::ZonedDateTime) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(zdt.timestamp().as_millisecond())
}
