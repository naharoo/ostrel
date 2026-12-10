use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::num::NonZeroU32;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use ostrel_config::token_limit_violations;

/// Below this many tracked keys a limiter never prunes, so small key sets cost no scans.
const PRUNE_THRESHOLD: usize = 1024;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// A rate in the GCRA sense: on average `per_second` requests, and up to `burst` at one instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    emission_interval: Duration,
    burst_tolerance: Duration,
}

/// A rate or burst of the token endpoint that the config rules refuse, which no limit is built from.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the token endpoint limits are refused: {}", .violations.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
pub struct TokenLimitsRefused {
    pub violations: Vec<ostrel_config::Violation>,
}

/// A request over its limit, and how long until the limit admits one again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("rate limited; retry after {retry_after:?}")]
pub struct RateLimited {
    pub retry_after: Duration,
}

/// Node-local GCRA limiting per key, with the current time passed in.
#[derive(Debug)]
pub(crate) struct RateLimiter<K> {
    limit: RateLimit,
    state: Mutex<LimiterState<K>>,
}

#[derive(Debug)]
struct LimiterState<K> {
    theoretical_arrivals: HashMap<K, SystemTime>,
    /// The latest time any request brought: a clock that goes back must not shift the limits of every key.
    latest: Option<SystemTime>,
    prune_at: usize,
}

impl RateLimit {
    /// The limit of `per_second` requests on average and `burst` at one instant, or the rules of the token
    /// endpoint's limits it breaks: no rate or burst the config refuses builds a limit.
    pub fn new(per_second: NonZeroU32, burst: NonZeroU32) -> Result<Self, TokenLimitsRefused> {
        let violations = token_limit_violations(per_second.get(), burst.get());
        if violations.is_empty() {
            Ok(Self::of(per_second, burst))
        } else {
            Err(TokenLimitsRefused { violations })
        }
    }

    /// The emission interval is a whole number of nanoseconds, rounded down; the caller has seen to it that the
    /// rate is one the rules of the token endpoint's limits allow.
    pub(super) const fn of(per_second: NonZeroU32, burst: NonZeroU32) -> Self {
        let emission_interval = Duration::from_nanos(NANOS_PER_SECOND / per_second.get() as u64);
        Self {
            emission_interval,
            burst_tolerance: emission_interval.saturating_mul(burst.get() - 1),
        }
    }
}

impl<K: Eq + Hash> RateLimiter<K> {
    pub(crate) fn new(limit: RateLimit) -> Self {
        Self {
            limit,
            state: Mutex::new(LimiterState {
                theoretical_arrivals: HashMap::new(),
                latest: None,
                prune_at: PRUNE_THRESHOLD,
            }),
        }
    }

    /// Admits one request for `key` at `now`, or refuses it without counting it.
    pub(crate) fn admit<Q>(&self, key: &Q, now: SystemTime) -> Result<(), RateLimited>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ToOwned<Owned = K> + ?Sized,
    {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = state.advance(now);
        let arrival = state
            .theoretical_arrivals
            .get(key)
            .copied()
            .map_or(now, |arrival| arrival.max(now));
        let ahead = arrival.duration_since(now).unwrap_or(Duration::ZERO);
        if ahead > self.limit.burst_tolerance {
            return Err(RateLimited {
                retry_after: ahead.saturating_sub(self.limit.burst_tolerance),
            });
        }
        let next_arrival =
            arrival
                .checked_add(self.limit.emission_interval)
                .ok_or(RateLimited {
                    retry_after: self.limit.emission_interval,
                })?;
        if let Some(tracked) = state.theoretical_arrivals.get_mut(key) {
            *tracked = next_arrival;
        } else {
            state.prune_if_large(now);
            state
                .theoretical_arrivals
                .insert(key.to_owned(), next_arrival);
        }
        Ok(())
    }

    #[cfg(test)]
    fn tracked_keys(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .theoretical_arrivals
            .len()
    }
}

impl<K> LimiterState<K> {
    fn advance(&mut self, now: SystemTime) -> SystemTime {
        let latest = self.latest.map_or(now, |latest| latest.max(now));
        self.latest = Some(latest);
        latest
    }

    /// Forgets keys whose theoretical arrival has passed: they would be admitted with a full burst anyway.
    fn prune_if_large(&mut self, now: SystemTime) {
        if self.theoretical_arrivals.len() < self.prune_at {
            return;
        }
        self.theoretical_arrivals
            .retain(|_, arrival| *arrival > now);
        self.prune_at = PRUNE_THRESHOLD.max(self.theoretical_arrivals.len().saturating_mul(2));
    }
}

#[cfg(test)]
#[path = "rate_limit_test.rs"]
mod rate_limit_test;
