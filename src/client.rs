//! Identifying the client of a request, for login throttling.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};

static WARNED: AtomicBool = AtomicBool::new(false);

/// The client's address: the last `X-Forwarded-For` entry when the proxy
/// is trusted (that entry is the one the proxy itself appended), else the
/// TCP peer address.
pub fn key(headers: &HeaderMap, extensions: &Extensions, trust_forwarded_for: bool) -> String {
    if trust_forwarded_for
        && let Some(forwarded) = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .rfind(|v| !v.is_empty())
    {
        return forwarded.to_owned();
    }
    if !trust_forwarded_for
        && headers.contains_key("x-forwarded-for")
        && !WARNED.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(
            "requests carry X-Forwarded-For but trust_forwarded_for is off: behind a reverse \
             proxy every client shares the proxy's address, so login throttling applies to all \
             of them together. Enable trust_forwarded_for if the proxy sets the header."
        );
    }
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip().to_string())
        .unwrap_or_else(|| "unknown".to_owned())
}
