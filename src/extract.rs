//! Readability-style extraction of an Article's main content from its page.

use crate::sanitize;

/// The main content of `html` (fetched from `url`) as sanitised HTML.
pub fn main_content(html: &str, url: &str) -> Result<String, String> {
    let mut readability = dom_smoothie::Readability::new(html, Some(url), None)
        .map_err(|e| format!("could not read the page: {e}"))?;
    let article = readability
        .parse()
        .map_err(|e| format!("no article found on the page: {e}"))?;
    Ok(sanitize::html(&article.content, Some(url)))
}
