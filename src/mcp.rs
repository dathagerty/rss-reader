//! MCP server for agents (Streamable HTTP at /mcp, bearer-token auth).
//!
//! Tools only. Reading tools never mark anything Read; agents can mark Read
//! or Star explicitly and add Feeds, but cannot delete anything or change
//! Folders or Feed settings.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{Json, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::{
    AddFeed, AgentArticle, AgentFeed, ArticleQuery, Core, FeedFormat, Id, Page, SubscribeError,
};
use crate::sanitize;

/// Characters of Markdown returned per `get_article` call.
const CONTENT_PIECE: usize = 20_000;
const EXCERPT_CHARS: usize = 280;

pub fn router(core: Core) -> Router {
    let service_core = core.clone();
    let service: StreamableHttpService<Reader, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(Reader::new(service_core.clone())),
        Arc::default(),
        // Every request carries a bearer token a rebinding page cannot have,
        // so the localhost-only Host check (anti DNS rebinding) is not needed
        // and would break access through a reverse proxy.
        StreamableHttpServerConfig::default().disable_allowed_hosts(),
    );
    Router::new()
        .nest_service("/mcp", service)
        .layer(middleware::from_fn_with_state(core, require_token))
}

async fn require_token(State(core): State<Core>, req: Request, next: Next) -> Response {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .map(str::to_owned);
    match token {
        Some(token) => match core.verify_agent_token(&token).await {
            Ok(Some(_)) => next.run(req).await,
            Ok(None) => unauthorized(),
            Err(err) => {
                tracing::error!(error = %err, "token check failed");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        },
        None => unauthorized(),
    }
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer realm=\"rss-reader\"")],
        "a valid agent token is required",
    )
        .into_response()
}

#[derive(Clone)]
pub struct Reader {
    core: Core,
    tool_router: ToolRouter<Self>,
}

#[derive(Serialize, JsonSchema)]
struct FeedList {
    feeds: Vec<FeedInfo>,
}

#[derive(Serialize, JsonSchema)]
struct FeedInfo {
    id: Id,
    title: String,
    /// "syndication" (RSS/Atom/JSON Feed) or "standard.site".
    kind: String,
    url: String,
    /// The Folder the Feed is in, if any; its id works with
    /// `list_articles`' `folder_id`.
    folder: Option<FolderRef>,
    unread: i64,
}

#[derive(Serialize, JsonSchema)]
struct FolderRef {
    id: Id,
    name: String,
}

#[derive(Deserialize, JsonSchema, Default)]
struct ListArticles {
    /// Only Articles of this Feed.
    feed_id: Option<Id>,
    /// Only Articles of Feeds in this Folder.
    folder_id: Option<Id>,
    /// Only unread Articles.
    #[serde(default)]
    unread_only: bool,
    /// Only Starred Articles.
    #[serde(default)]
    starred_only: bool,
    /// Only Articles published (or first seen) at or after this RFC 3339 time.
    since: Option<DateTime<Utc>>,
    /// 1-based page number (50 Articles per page).
    page: Option<u32>,
}

#[derive(Serialize, JsonSchema)]
struct ArticleListing {
    articles: Vec<ArticleInfo>,
    page: u32,
    has_more: bool,
}

#[derive(Serialize, JsonSchema)]
struct ArticleInfo {
    id: Id,
    title: String,
    feed_id: Id,
    feed_title: String,
    link: Option<String>,
    published_at: Option<DateTime<Utc>>,
    is_read: bool,
    is_starred: bool,
    /// The first few hundred characters of the text.
    excerpt: String,
}

#[derive(Deserialize, JsonSchema)]
struct GetArticle {
    id: Id,
    /// Include the body as Markdown (in pieces of about 20,000 characters).
    #[serde(default)]
    include_content: bool,
    /// Character offset to continue from (the previous `next_offset`).
    #[serde(default)]
    offset: usize,
}

#[derive(Serialize, JsonSchema)]
struct ArticleDetail {
    id: Id,
    title: String,
    feed_id: Id,
    feed_title: String,
    link: Option<String>,
    author: Option<String>,
    published_at: Option<DateTime<Utc>>,
    is_read: bool,
    is_starred: bool,
    word_count: usize,
    excerpt: String,
    /// Markdown body piece, only with `include_content`.
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    /// Pass as `offset` to get the next piece; absent at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
struct SearchArticles {
    /// Words to search for; every word must match (title or text).
    query: String,
    /// 1-based page number (50 results per page).
    page: Option<u32>,
}

#[derive(Serialize, JsonSchema)]
struct SearchListing {
    articles: Vec<SearchHitInfo>,
    page: u32,
    has_more: bool,
}

#[derive(Serialize, JsonSchema)]
struct SearchHitInfo {
    id: Id,
    title: String,
    feed_id: Id,
    feed_title: String,
    is_read: bool,
    /// Text around the match.
    excerpt: String,
}

#[derive(Deserialize, JsonSchema)]
struct SetRead {
    ids: Vec<Id>,
    /// true marks Read, false marks unread.
    read: bool,
}

#[derive(Deserialize, JsonSchema)]
struct SetStarred {
    ids: Vec<Id>,
    /// true Stars, false unstars.
    starred: bool,
}

#[derive(Serialize, JsonSchema)]
struct Updated {
    updated_ids: Vec<Id>,
    /// Ids that matched no Article (nothing was done for them).
    unknown_ids: Vec<Id>,
}

#[derive(Deserialize, JsonSchema)]
struct AddFeedRequest {
    /// A feed URL, a website URL, an @handle, or an at:// Publication URI.
    url: String,
}

#[derive(Serialize, JsonSchema)]
struct AddFeedResult {
    /// The Feed now followed, if one was chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    feed: Option<FeedInfo>,
    /// When no default exists (e.g. a handle with several Publications):
    /// call add_feed again with one of these URLs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    candidates: Vec<CandidateInfo>,
}

#[derive(Serialize, JsonSchema)]
struct CandidateInfo {
    url: String,
    title: Option<String>,
    format: String,
}

#[tool_router]
impl Reader {
    fn new(core: Core) -> Reader {
        Reader {
            core,
            tool_router: Self::tool_router() + Self::write_router(),
        }
    }

    #[tool(description = "List the Feeds the owner follows, with their Folder and unread count.")]
    async fn list_feeds(&self) -> Result<Json<FeedList>, String> {
        let feeds = self.core.agent_feeds().await.map_err(internal)?;
        Ok(Json(FeedList {
            feeds: feeds.into_iter().map(feed_info).collect(),
        }))
    }

    #[tool(
        description = "List Articles newest first (50 per page) with metadata and a short \
        excerpt, optionally filtered by Feed, Folder, unread, Starred, or date. Never \
        includes bodies; use get_article for those. Does not mark anything Read."
    )]
    async fn list_articles(
        &self,
        Parameters(p): Parameters<ListArticles>,
    ) -> Result<Json<ArticleListing>, String> {
        let query = ArticleQuery {
            feed_id: p.feed_id,
            folder_id: p.folder_id,
            unread_only: p.unread_only,
            starred_only: p.starred_only,
            since: p.since,
        };
        let page = p.page.unwrap_or(1).max(1);
        let (rows, has_more) = self
            .core
            .agent_articles(&query, Page(page))
            .await
            .map_err(internal)?;
        Ok(Json(ArticleListing {
            articles: rows.into_iter().map(article_info).collect(),
            page,
            has_more,
        }))
    }

    #[tool(
        description = "Get one Article's metadata, link, and excerpt. With include_content, \
        also its body as Markdown, about 20,000 characters at a time: pass next_offset \
        back as offset for the next piece. Does not mark the Article Read."
    )]
    async fn get_article(
        &self,
        Parameters(p): Parameters<GetArticle>,
    ) -> Result<Json<ArticleDetail>, String> {
        let article = self
            .core
            .article(p.id)
            .await
            .map_err(internal)?
            .ok_or_else(|| format!("No Article with id {}", p.id))?;
        let text = sanitize::html_to_text(article.content());
        let (content, next_offset) = if p.include_content {
            let markdown = htmd::convert(article.content()).map_err(|e| e.to_string())?;
            let (piece, next) = piece(&markdown, p.offset);
            (Some(piece), next)
        } else {
            (None, None)
        };
        Ok(Json(ArticleDetail {
            id: article.id,
            title: article.title,
            feed_id: article.feed_id,
            feed_title: article.feed_title,
            link: article.link,
            author: article.author,
            published_at: article.published_at,
            is_read: article.is_read,
            is_starred: article.is_starred,
            word_count: text.split_whitespace().count(),
            excerpt: excerpt(&text),
            content,
            next_offset,
        }))
    }
}

#[tool_router(router = write_router)]
impl Reader {
    #[tool(
        description = "Full-text search over all Articles (title and text; every word must \
        match), best matches first, 50 per page. Returns metadata and an excerpt around the \
        match, never bodies."
    )]
    async fn search_articles(
        &self,
        Parameters(p): Parameters<SearchArticles>,
    ) -> Result<Json<SearchListing>, String> {
        let page = p.page.unwrap_or(1).max(1);
        let results = self
            .core
            .search(&p.query, Page(page), false)
            .await
            .map_err(internal)?;
        Ok(Json(SearchListing {
            articles: results
                .hits
                .iter()
                .map(|h| SearchHitInfo {
                    id: h.id,
                    title: h.title.clone(),
                    feed_id: h.feed_id,
                    feed_title: h.feed_title.clone(),
                    is_read: h.is_read,
                    excerpt: h.snippet_text(),
                })
                .collect(),
            page,
            has_more: results.has_more,
        }))
    }

    #[tool(
        description = "Mark Articles Read (read: true) or unread (read: false). Only do this \
        when the owner asks; reading an Article yourself does not make it Read."
    )]
    async fn set_read(&self, Parameters(p): Parameters<SetRead>) -> Result<Json<Updated>, String> {
        let known = self
            .core
            .existing_article_ids(&p.ids)
            .await
            .map_err(internal)?;
        self.core.set_read(&known, p.read).await.map_err(internal)?;
        Ok(Json(updated(&p.ids, known)))
    }

    #[tool(
        description = "Star (starred: true) or unstar (starred: false) Articles. Starred \
        Articles are kept forever."
    )]
    async fn set_starred(
        &self,
        Parameters(p): Parameters<SetStarred>,
    ) -> Result<Json<Updated>, String> {
        let known = self
            .core
            .existing_article_ids(&p.ids)
            .await
            .map_err(internal)?;
        self.core
            .set_starred(&known, p.starred)
            .await
            .map_err(internal)?;
        Ok(Json(updated(&p.ids, known)))
    }

    #[tool(
        description = "Follow a new Feed. Accepts a feed URL, a website URL (its feeds are \
        discovered; RSS is preferred), an @handle, or an at:// standard.site Publication URI. \
        Returns the Feed, or candidates to choose from when there is no default."
    )]
    async fn add_feed(
        &self,
        Parameters(p): Parameters<AddFeedRequest>,
    ) -> Result<Json<AddFeedResult>, String> {
        let id = match self.core.add_feed(&p.url).await {
            Ok(AddFeed::Subscribed(id)) => id,
            Ok(AddFeed::Choose(candidates)) => {
                // Candidates come ordered with the default (RSS) first; a
                // syndication feed is a safe default, a pick among several
                // Publications is not.
                match candidates.first() {
                    Some(c) if c.format != FeedFormat::StandardSite => {
                        self.core.subscribe(&c.url).await.map_err(subscribe_error)?
                    }
                    _ => {
                        return Ok(Json(AddFeedResult {
                            feed: None,
                            candidates: candidates
                                .into_iter()
                                .map(|c| CandidateInfo {
                                    format: c.format.label().to_owned(),
                                    url: c.url,
                                    title: c.title,
                                })
                                .collect(),
                        }));
                    }
                }
            }
            Err(err) => return Err(subscribe_error(err)),
        };
        let feed = self
            .core
            .agent_feed(id)
            .await
            .map_err(internal)?
            .ok_or("Feed vanished")?;
        Ok(Json(AddFeedResult {
            feed: Some(feed_info(feed)),
            candidates: Vec::new(),
        }))
    }
}

fn updated(requested: &[Id], known: Vec<Id>) -> Updated {
    let unknown_ids = requested
        .iter()
        .filter(|id| !known.contains(id))
        .copied()
        .collect();
    Updated {
        updated_ids: known,
        unknown_ids,
    }
}

fn subscribe_error(err: SubscribeError) -> String {
    match err {
        SubscribeError::Other(err) => internal(err),
        err => err.to_string(),
    }
}

fn feed_info(f: AgentFeed) -> FeedInfo {
    FeedInfo {
        id: f.id,
        title: f.title,
        kind: if f.kind == "standard_site" {
            "standard.site".into()
        } else {
            f.kind
        },
        url: f.url,
        folder: f
            .folder_id
            .zip(f.folder)
            .map(|(id, name)| FolderRef { id, name }),
        unread: f.unread,
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Reader {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("rss-reader", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "The owner's Feeds and Articles. Browse with list_feeds and list_articles \
                 (cheap: metadata and excerpts), then read with get_article. Reading never \
                 marks anything Read.",
            )
    }
}

fn article_info(a: AgentArticle) -> ArticleInfo {
    ArticleInfo {
        excerpt: excerpt(&sanitize::html_to_text(&a.body)),
        id: a.id,
        title: a.title,
        feed_id: a.feed_id,
        feed_title: a.feed_title,
        link: a.link,
        published_at: a.published_at,
        is_read: a.is_read,
        is_starred: a.is_starred,
    }
}

fn excerpt(text: &str) -> String {
    let mut out: String = text.chars().take(EXCERPT_CHARS).collect();
    if text.chars().count() > EXCERPT_CHARS {
        out.push('…');
    }
    out
}

/// The piece of `text` starting at character `offset`: up to CONTENT_PIECE
/// characters, ending at a paragraph break when one is near the limit.
fn piece(text: &str, offset: usize) -> (String, Option<usize>) {
    let chars: Vec<char> = text.chars().collect();
    let start = offset.min(chars.len());
    let mut end = (start + CONTENT_PIECE).min(chars.len());
    if end < chars.len() {
        let window_start = end.saturating_sub(CONTENT_PIECE / 10).max(start + 1);
        if let Some(pos) = (window_start..end)
            .rev()
            .find(|&i| chars[i - 1] == '\n' && chars[i] == '\n')
        {
            end = pos + 1;
        }
    }
    let piece: String = chars[start..end].iter().collect();
    (piece, (end < chars.len()).then_some(end))
}

fn internal(err: anyhow::Error) -> String {
    tracing::error!(error = %err, "MCP tool failed");
    "internal error".to_owned()
}
