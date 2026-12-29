use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use ostrel_config::JwksConfig;

use super::jwks_fetcher::JwksFetchError;
use crate::jwt::KeySet;
use crate::untrusted::Untrusted;

/// One fetch of an issuer's key set.
pub type KeySetFetch = Pin<Box<dyn Future<Output = Result<KeySet, JwksFetchError>> + Send>>;

/// Starts a fetch of one issuer's key set: [`HttpJwksFetcher::into_fetch_key_set`](super::HttpJwksFetcher) in
/// production, a scripted function in tests.
pub type FetchKeySet = Arc<dyn Fn() -> KeySetFetch + Send + Sync>;

/// How often an issuer's key set is fetched again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JwksRefreshPolicy {
    refresh_interval: Duration,
    min_refetch_interval: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JwksRefreshPolicyError {
    #[error("the key-set refresh interval must be greater than zero")]
    ZeroRefreshInterval,
    #[error("the minimum key-set refetch interval must be greater than zero")]
    ZeroMinRefetchInterval,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwksCacheError {
    #[error("the issuer has no key with kid {:?}", kid.as_deref().map(Untrusted::new))]
    UnknownKey { kid: Option<String> },
    #[error("the issuer's keys could not be fetched yet")]
    KeysUnavailable,
    #[error(transparent)]
    Fetch(JwksFetchError),
}

/// One issuer's key set, fetched on first use, again once older than `refresh_interval` (by a lookup, unless a
/// task holds its renewal, see [`JwksCache::refreshed_in_background`]), and again for an unknown `kid`, but never
/// twice within `min_refetch_interval`, so tokens with made-up kids cannot flood the issuer.
pub struct JwksCache {
    fetch: FetchKeySet,
    policy: JwksRefreshPolicy,
    state: Arc<Mutex<CacheState>>,
    #[cfg(test)]
    reads: ReadsOfTheGeneration,
}

/// Changes the keys right after each read of the generation from the `n`th on, which holds open the race of a
/// refresh that lands between two reads.
#[cfg(test)]
#[derive(Default)]
struct ReadsOfTheGeneration {
    made: std::sync::atomic::AtomicUsize,
    change_from: std::sync::atomic::AtomicUsize,
}

type FetchOutcome = Result<Arc<KeySet>, JwksFetchError>;

/// The fetch in flight, which runs in a task of its own so that no request that waits for it can cancel it.
type Flight = tokio::sync::watch::Receiver<Option<FetchOutcome>>;

/// The right of a task to renew a cache's keys, which it holds while it does.
pub struct BackgroundRefresh {
    cache: Arc<JwksCache>,
}

impl Drop for BackgroundRefresh {
    fn drop(&mut self) {
        self.cache.lock().refreshed_in_background -= 1;
    }
}

/// What a key-set cache can answer a lookup with before it fetches.
enum Lookup {
    Fresh(Arc<KeySet>),
    /// Old, but fetching again is not yet allowed.
    Stale(Arc<KeySet>),
    Refused(JwksCacheError),
    /// Fetching is allowed; the keys held for the `kid`, if any, are what a failed fetch falls back to.
    MayFetch(Option<Arc<KeySet>>),
}

#[derive(Default)]
struct CacheState {
    keys: Option<Arc<KeySet>>,
    fetched_at: Option<SystemTime>,
    last_attempt: Option<SystemTime>,
    /// One fetch is in flight at a time, and whoever needs one meanwhile waits for it.
    flight: Option<Flight>,
    /// How many tasks hold the renewal of the keys.
    refreshed_in_background: usize,
    /// How many times the keys held changed, counted into a counter that issuers may share.
    changes: Arc<AtomicU64>,
}

impl JwksRefreshPolicy {
    pub fn new(
        refresh_interval: Duration,
        min_refetch_interval: Duration,
    ) -> Result<Self, JwksRefreshPolicyError> {
        if refresh_interval.is_zero() {
            return Err(JwksRefreshPolicyError::ZeroRefreshInterval);
        }
        if min_refetch_interval.is_zero() {
            return Err(JwksRefreshPolicyError::ZeroMinRefetchInterval);
        }
        Ok(Self {
            refresh_interval,
            min_refetch_interval,
        })
    }
}

impl TryFrom<&JwksConfig> for JwksRefreshPolicy {
    type Error = JwksRefreshPolicyError;

    fn try_from(config: &JwksConfig) -> Result<Self, Self::Error> {
        Self::new(
            config.refresh_interval.into(),
            config.min_refetch_interval.into(),
        )
    }
}

impl JwksCache {
    pub fn new(fetch: FetchKeySet, policy: JwksRefreshPolicy) -> Self {
        Self {
            fetch,
            policy,
            state: Arc::default(),
            #[cfg(test)]
            reads: ReadsOfTheGeneration::default(),
        }
    }

    /// Counts the changes of its keys into `counter`, which the key-set caches of several issuers share, so that
    /// one read of it tells whether the keys of any of them changed.
    #[must_use]
    pub fn counting_changes_into(self, counter: Arc<AtomicU64>) -> Self {
        self.lock().changes = counter;
        self
    }

    #[cfg(test)]
    pub(crate) fn change_keys_after_each_read_of_the_generation_from(&self, nth: usize) {
        self.reads
            .change_from
            .store(nth, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    fn after_read_of_the_generation(&self) {
        use Ordering::SeqCst;
        let nth = self.reads.made.fetch_add(1, SeqCst) + 1;
        let from = self.reads.change_from.load(SeqCst);
        if from != 0 && nth >= from {
            let state = self.lock();
            state.changes.fetch_add(1, SeqCst);
        }
    }

    /// The key set to verify a token with `kid` (any key, without one) at `now`. A failed fetch keeps the keys
    /// fetched before. A lookup whose `kid` the cache holds never waits for another lookup's fetch: it is served
    /// from what the cache holds. A lookup that needs a fetch waits for the one in flight instead of making its own.
    /// A fetch goes on when the lookup that started it is dropped.
    pub async fn key_set(
        &self,
        kid: Option<&str>,
        now: SystemTime,
    ) -> Result<Arc<KeySet>, JwksCacheError> {
        loop {
            let step = {
                let mut state = self.lock();
                match (self.lookup(&state, kid, now), state.flight.clone()) {
                    (Lookup::Fresh(keys) | Lookup::Stale(keys), _)
                    | (Lookup::MayFetch(Some(keys)), Some(_)) => Step::Answer(Ok(keys)),
                    (Lookup::Refused(error), None) => Step::Answer(Err(error)),
                    (Lookup::MayFetch(known), None) => {
                        Step::Fetch(self.start(&mut state, now), known)
                    }
                    (Lookup::MayFetch(None) | Lookup::Refused(_), Some(flight)) => {
                        Step::Wait(flight)
                    }
                }
            };
            match step {
                Step::Answer(answer) => return answer,
                Step::Wait(flight) => {
                    finished(flight).await;
                }
                Step::Fetch(flight, known) => {
                    if let Some(outcome) = finished(flight).await {
                        return outcome.or_else(|error| known.ok_or(JwksCacheError::Fetch(error)));
                    }
                }
            }
        }
    }

    /// Fetches the key set now unless one is held, whatever the rate limit of tokens says: a fetch the node
    /// chose to make is not a flood. Waits for a fetch in flight instead of making its own.
    pub async fn warm(&self, now: SystemTime) -> Result<(), JwksFetchError> {
        loop {
            let flight = {
                let mut state = self.lock();
                if state.keys.is_some() {
                    return Ok(());
                }
                self.join_or_start(&mut state, now)
            };
            match flight {
                Joined(flight) => {
                    finished(flight).await;
                }
                Started(flight) => {
                    if let Some(outcome) = finished(flight).await {
                        return outcome.map(|_keys| ());
                    }
                }
            }
        }
    }

    /// Fetches the key set now, whether or not one is held and whatever the rate limit of tokens says. A failed
    /// fetch keeps the keys held. Waits for a fetch in flight instead of making its own.
    pub async fn refresh(&self, now: SystemTime) -> Result<(), JwksFetchError> {
        loop {
            let flight = {
                let mut state = self.lock();
                self.join_or_start(&mut state, now)
            };
            match flight {
                Joined(flight) => {
                    finished(flight).await;
                }
                Started(flight) => {
                    if let Some(outcome) = finished(flight).await {
                        return outcome.map(|_keys| ());
                    }
                }
            }
        }
    }

    /// How many times the keys held changed since the cache was made: a fetch that brings the same keys is no
    /// change. What was verified under an earlier generation was verified under keys that may be gone.
    pub fn generation(&self) -> u64 {
        let generation = self.lock().changes.load(Ordering::SeqCst);
        #[cfg(test)]
        self.after_read_of_the_generation();
        generation
    }

    /// The generation of the keys where `keys` are the keys held now, so that what was verified with them is
    /// known to be verified under that generation.
    pub fn generation_if_held(&self, keys: &Arc<KeySet>) -> Option<u64> {
        let held = {
            let state = self.lock();
            state
                .keys
                .as_ref()
                .filter(|held| Arc::ptr_eq(held, keys))
                .map(|_held| state.changes.load(Ordering::SeqCst))
        };
        #[cfg(test)]
        self.after_read_of_the_generation();
        held
    }

    pub fn refresh_interval(&self) -> Duration {
        self.policy.refresh_interval
    }

    /// Hands the renewal of the keys held to a task that calls [`JwksCache::refresh`] every `refresh_interval`: for
    /// as long as the returned guard lives, a lookup is served the keys held however old they are, and never
    /// waits on a fetch for their age.
    pub fn refreshed_in_background(self: &Arc<Self>) -> BackgroundRefresh {
        self.lock().refreshed_in_background += 1;
        BackgroundRefresh {
            cache: Arc::clone(self),
        }
    }

    fn join_or_start(&self, state: &mut CacheState, now: SystemTime) -> Own {
        match state.flight.clone() {
            Some(flight) => Joined(flight),
            None => Started(self.start(state, now)),
        }
    }

    /// Records the attempt and runs the fetch in a task of its own, which keeps its keys and ends the flight
    /// whether or not anyone still waits for it. The caller holds the state, so the attempt and the flight appear
    /// together.
    fn start(&self, state: &mut CacheState, now: SystemTime) -> Flight {
        let (outcome_to, flight) = tokio::sync::watch::channel(None);
        state.last_attempt = Some(now);
        state.flight = Some(flight.clone());
        let fetch = (self.fetch)();
        let shared = Arc::clone(&self.state);
        tokio::spawn(async move {
            let mut ending = EndsFlight {
                state: &shared,
                armed: true,
            };
            let outcome = fetch.await.map(Arc::new);
            {
                let mut state = lock(&shared);
                if let Ok(keys) = &outcome {
                    if state.keys.as_deref() != Some(&**keys) {
                        state.changes.fetch_add(1, Ordering::SeqCst);
                        state.keys = Some(Arc::clone(keys));
                    }
                    state.fetched_at = Some(now);
                }
                state.flight = None;
            }
            ending.armed = false;
            outcome_to.send_replace(Some(outcome));
        });
        flight
    }

    fn lookup(&self, state: &CacheState, kid: Option<&str>, now: SystemTime) -> Lookup {
        let known = state
            .keys
            .as_ref()
            .filter(|keys| keys.contains_kid(kid))
            .map(Arc::clone);
        let fresh = state.refreshed_in_background > 0
            || state
                .fetched_at
                .is_some_and(|fetched_at| elapsed(fetched_at, now) < self.policy.refresh_interval);
        let may_fetch = state.last_attempt.is_none_or(|attempted_at| {
            elapsed(attempted_at, now) >= self.policy.min_refetch_interval
        });
        match (known, fresh, may_fetch) {
            (Some(keys), true, _) => Lookup::Fresh(keys),
            (Some(keys), false, false) => Lookup::Stale(keys),
            (None, _, false) if state.keys.is_some() => {
                Lookup::Refused(JwksCacheError::UnknownKey {
                    kid: kid.map(str::to_owned),
                })
            }
            (None, _, false) => Lookup::Refused(JwksCacheError::KeysUnavailable),
            (known, _, true) => Lookup::MayFetch(known),
        }
    }

    /// The state is only ever replaced field by field, so a panic elsewhere cannot leave it inconsistent.
    fn lock(&self) -> MutexGuard<'_, CacheState> {
        lock(&self.state)
    }
}

fn lock(state: &Mutex<CacheState>) -> MutexGuard<'_, CacheState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a request joined the fetch in flight or started one.
enum Own {
    Joined(Flight),
    Started(Flight),
}

use Own::{Joined, Started};

/// What a lookup does after it has looked at the cache and the flight.
enum Step {
    Answer(Result<Arc<KeySet>, JwksCacheError>),
    Wait(Flight),
    /// Its own fetch started; the keys held for the `kid`, if any, are what a failed fetch falls back to.
    Fetch(Flight, Option<Arc<KeySet>>),
}

/// The outcome of a flight, or `None` when its task ended without one.
async fn finished(mut flight: Flight) -> Option<FetchOutcome> {
    flight
        .wait_for(Option::is_some)
        .await
        .ok()
        .and_then(|outcome| outcome.clone())
}

/// Ends the flight when the fetch's task unwinds before it could.
struct EndsFlight<'a> {
    state: &'a Mutex<CacheState>,
    armed: bool,
}

impl Drop for EndsFlight<'_> {
    fn drop(&mut self) {
        if self.armed {
            lock(self.state).flight = None;
        }
    }
}

/// A clock that went back counts as no time elapsed.
fn elapsed(earlier: SystemTime, now: SystemTime) -> Duration {
    now.duration_since(earlier).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
#[path = "jwks_cache_test.rs"]
mod jwks_cache_test;
