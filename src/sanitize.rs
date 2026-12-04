//! Make untrusted HTML from Feeds safe to render.

use std::sync::LazyLock;

use ammonia::UrlRelative;
use url::Url;

/// Strip scripts, event handlers, and other active content; resolve relative
/// URLs against `base` so the content works outside its original page.
pub fn html(dirty: &str, base: Option<&str>) -> String {
    let mut builder = ammonia::Builder::default();
    builder.link_rel(Some("noopener noreferrer"));
    if let Some(base) = base.and_then(|b| Url::parse(b).ok()) {
        builder.url_relative(UrlRelative::RewriteWithBase(base));
    } else {
        builder.url_relative(UrlRelative::Deny);
    }
    builder.clean(dirty).to_string()
}

/// Render plain text as escaped HTML paragraphs.
pub fn text_to_html(text: &str) -> String {
    static BLANK_LINES: LazyLock<regex_lite::Regex> =
        LazyLock::new(|| regex_lite::Regex::new(r"\n\s*\n").unwrap());
    BLANK_LINES
        .split(text.trim())
        .filter(|p| !p.trim().is_empty())
        .map(|p| format!("<p>{}</p>", ammonia::clean_text(p.trim())))
        .collect()
}

/// Visible text of an HTML fragment, for indexing and excerpts.
pub fn html_to_text(html: &str) -> String {
    let fragment = scraper::Html::parse_fragment(html);
    fragment
        .root_element()
        .text()
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}
