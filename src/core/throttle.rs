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
    /// Count an attempt by `client` before its password is checked, so
    /// parallel guesses cannot all slip past the limit. `Err` carries how
    /// long the client must wait. A success clears the count.
    pub(super) fn attempt(&self, client: &str, now: DateTime<Utc>) -> Result<(), Duration> {
        let mut failures = self.failures.lock().unwrap();
        if let Some(recent) = failures.get_mut(client) {
            while recent.front().is_some_and(|t| now - *t >= WINDOW) {
                recent.pop_front();
            }
            if recent.len() >= MAX_FAILURES {
                let oldest = *recent.front().expect("non-empty");
                return Err((oldest + WINDOW - now).max(Duration::seconds(1)));
            }
        } else if failures.len() >= MAX_CLIENTS {
            // Make room: forget idle clients, else the least recently active.
            failures.retain(|_, times| times.back().is_some_and(|t| now - *t < WINDOW));
            if failures.len() >= MAX_CLIENTS
                && let Some(stalest) = failures
                    .iter()
                    .min_by_key(|(_, times)| times.back().copied())
                    .map(|(key, _)| key.clone())
            {
                failures.remove(&stalest);
            }
        }
        failures
            .entry(client.to_owned())
            .or_default()
            .push_back(now);
        Ok(())
    }

    pub(super) fn succeeded(&self, client: &str) {
        self.failures.lock().unwrap().remove(client);
    }
}
