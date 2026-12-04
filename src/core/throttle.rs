//! Throttling of password guesses, per client.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};

/// Failed password checks allowed per client within [`WINDOW`].
const MAX_FAILURES: usize = 5;
const WINDOW: Duration = Duration::minutes(15);
/// Forget idle clients once this many are tracked, so memory stays bounded.
const MAX_CLIENTS: usize = 10_000;

#[derive(Default)]
pub(super) struct Throttle {
    failures: Mutex<HashMap<String, VecDeque<DateTime<Utc>>>>,
}

impl Throttle {
    /// How long `client` must wait before trying again, if at all.
    pub(super) fn wait(&self, client: &str, now: DateTime<Utc>) -> Option<Duration> {
        let mut failures = self.failures.lock().unwrap();
        let recent = failures.get_mut(client)?;
        while recent.front().is_some_and(|t| now - *t >= WINDOW) {
            recent.pop_front();
        }
        if recent.len() < MAX_FAILURES {
            return None;
        }
        let oldest = *recent.front()?;
        Some((oldest + WINDOW - now).max(Duration::seconds(1)))
    }

    pub(super) fn failed(&self, client: &str, now: DateTime<Utc>) {
        let mut failures = self.failures.lock().unwrap();
        if failures.len() >= MAX_CLIENTS && !failures.contains_key(client) {
            failures.retain(|_, times| times.back().is_some_and(|t| now - *t < WINDOW));
        }
        failures
            .entry(client.to_owned())
            .or_default()
            .push_back(now);
    }

    pub(super) fn succeeded(&self, client: &str) {
        self.failures.lock().unwrap().remove(client);
    }
}
