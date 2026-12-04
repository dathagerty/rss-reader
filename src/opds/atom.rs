//! Minimal Atom/OPDS 1.2 document builder.

use std::fmt::Write as _;

use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, SecondsFormat, Utc};

use crate::epub::escape;

#[derive(Clone, Copy)]
pub enum Kind {
    Navigation,
    Acquisition,
}

impl Kind {
    fn media_type(self) -> &'static str {
        match self {
            Kind::Navigation => "application/atom+xml;profile=opds-catalog;kind=navigation",
            Kind::Acquisition => "application/atom+xml;profile=opds-catalog;kind=acquisition",
        }
    }
}

pub struct Link {
    rel: String,
    href: String,
    media_type: String,
}

impl Link {
    pub fn catalog(rel: &str, href: &str, kind: Kind) -> Link {
        Link {
            rel: rel.to_owned(),
            href: href.to_owned(),
            media_type: kind.media_type().to_owned(),
        }
    }

    pub fn epub(href: &str) -> Link {
        Link {
            rel: "http://opds-spec.org/acquisition/open-access".to_owned(),
            href: href.to_owned(),
            media_type: "application/epub+zip".to_owned(),
        }
    }

    pub fn image(rel: &str, href: &str) -> Link {
        Link {
            rel: rel.to_owned(),
            href: href.to_owned(),
            media_type: "image/jpeg".to_owned(),
        }
    }

    fn search_template() -> Link {
        Link {
            rel: "search".to_owned(),
            href: "/opds/search?q={searchTerms}".to_owned(),
            media_type: Kind::Acquisition.media_type().to_owned(),
        }
    }

    fn search_description() -> Link {
        Link {
            rel: "search".to_owned(),
            href: "/opds/search.xml".to_owned(),
            media_type: "application/opensearchdescription+xml".to_owned(),
        }
    }

    fn write(&self, out: &mut String) {
        let _ = write!(
            out,
            r#"<link rel="{}" href="{}" type="{}"/>"#,
            escape(&self.rel),
            escape(&self.href),
            escape(&self.media_type)
        );
    }
}

pub struct Entry {
    id: String,
    title: String,
    updated: DateTime<Utc>,
    content: Option<String>,
    links: Vec<Link>,
}

impl Entry {
    pub fn new(id: &str, title: &str, updated: DateTime<Utc>) -> Entry {
        Entry {
            id: id.to_owned(),
            title: title.to_owned(),
            updated,
            content: None,
            links: Vec::new(),
        }
    }

    pub fn content(mut self, text: &str) -> Entry {
        self.content = Some(text.to_owned());
        self
    }

    pub fn link(mut self, link: Link) -> Entry {
        self.links.push(link);
        self
    }
}

pub struct Catalog {
    id: String,
    title: String,
    kind: Kind,
    updated: DateTime<Utc>,
    links: Vec<Link>,
    entries: Vec<Entry>,
}

impl Catalog {
    pub fn new(
        id: &str,
        title: &str,
        kind: Kind,
        self_href: &str,
        updated: DateTime<Utc>,
    ) -> Catalog {
        Catalog {
            id: id.to_owned(),
            title: title.to_owned(),
            kind,
            updated,
            links: vec![
                Link::catalog("self", self_href, kind),
                Link::catalog("start", "/opds", Kind::Navigation),
                Link::search_description(),
                Link::search_template(),
            ],
            entries: Vec::new(),
        }
    }

    pub fn link(&mut self, link: Link) {
        self.links.push(link);
    }

    pub fn entry(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    pub fn render(&self) -> String {
        let mut out = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:opds="http://opds-spec.org/2010/catalog">"#,
        );
        let _ = write!(
            out,
            "<id>{}</id><title>{}</title><updated>{}</updated><author><name>rss-reader</name></author>",
            escape(&self.id),
            escape(&self.title),
            timestamp(self.updated)
        );
        self.links.iter().for_each(|l| l.write(&mut out));
        for entry in &self.entries {
            let _ = write!(
                out,
                "<entry><id>{}</id><title>{}</title><updated>{}</updated>",
                escape(&entry.id),
                escape(&entry.title),
                timestamp(entry.updated)
            );
            if let Some(content) = &entry.content {
                let _ = write!(out, r#"<content type="text">{}</content>"#, escape(content));
            }
            entry.links.iter().for_each(|l| l.write(&mut out));
            out.push_str("</entry>");
        }
        out.push_str("</feed>");
        out
    }
}

impl IntoResponse for Catalog {
    fn into_response(self) -> Response {
        (
            [(header::CONTENT_TYPE, self.kind.media_type())],
            self.render(),
        )
            .into_response()
    }
}

fn timestamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}
