//! Single-user, self-hosted Feed aggregator. See `GLOSSARY.md` and `docs/adr/`.

mod client;
pub mod clock;
pub mod config;
pub mod core;
mod discover;
mod epub;
mod extract;
mod fetch;
mod images;
mod mcp;
mod opds;
mod opml;
mod parse;
mod sanitize;
mod standard_site;
mod web;

use std::sync::Arc;

use axum::Router;

use crate::clock::Clock;
pub use crate::config::Config;
use crate::core::Core;

/// The assembled application: the core plus every HTTP surface over it.
#[derive(Clone)]
pub struct App {
    core: Core,
    config: Arc<Config>,
}

impl App {
    pub async fn build(config: &Config, clock: Arc<dyn Clock>) -> anyhow::Result<App> {
        let core = Core::open(config, clock).await?;
        Ok(App {
            core,
            config: Arc::new(config.clone()),
        })
    }

    /// Run every piece of background work that is due at the current time.
    /// The server calls this periodically; tests call it after moving the clock.
    pub async fn run_due_work(&self) -> anyhow::Result<()> {
        self.core.refresh_due_feeds().await?;
        self.core.apply_retention_if_due().await?;
        self.core.purge_expired_sessions().await
    }

    /// The HTTP routes. Serve them with
    /// `into_make_service_with_connect_info::<SocketAddr>()` so login
    /// throttling can see client addresses.
    pub fn router(&self) -> Router {
        web::router(self.core.clone(), self.config.clone())
            .merge(opds::router(
                self.core.clone(),
                self.config.trust_forwarded_for,
            ))
            .merge(mcp::router(self.core.clone()))
    }
}
