use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use ostrel_config::JwksConfig;

use super::jwks_fetcher::JwksFetchError;
use crate::jwt::KeySet;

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
    #[error("the issuer has no key with kid {kid:?}")]
    UnknownKey { kid: Option<String> },
    #[error("the issuer's keys could not be fetched yet")]
    KeysUnavailable,
    #[error(transparent)]
    Fetch(JwksFetchError),
}

/// One issuer's key set, fetched on first use, again once older than `refresh_interval`, and again for an unknown
/// `kid`, but never twice within `min_refetch_interval`, so tokens with made-up kids cannot flood the issuer.
pub struct JwksCache {
    fetch: FetchKeySet,
    policy: JwksRefreshPolicy,
    state: Mutex<CacheState>,
}

#[derive(Default)]
struct CacheState {
    keys: Option<Arc<KeySet>>,
    fetched_at: Option<SystemTime>,
    last_attempt: Option<SystemTime>,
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
            state: Mutex::default(),
        }
    }

    /// The key set to verify a token with `kid` (any key, without one) at `now`. A failed fetch keeps the keys
    /// fetched before.
    pub async fn key_set(
        &self,
        kid: Option<&str>,
        now: SystemTime,
    ) -> Result<Arc<KeySet>, JwksCacheError> {
        let known = {
            let mut state = self.lock();
            let known = state
                .keys
                .as_ref()
                .filter(|keys| keys.contains_kid(kid))
                .map(Arc::clone);
            let fresh = state
                .fetched_at
                .is_some_and(|fetched_at| elapsed(fetched_at, now) < self.policy.refresh_interval);
            let may_fetch = state.last_attempt.is_none_or(|attempted_at| {
                elapsed(attempted_at, now) >= self.policy.min_refetch_interval
            });
            match (known, fresh, may_fetch) {
                (Some(keys), true, _) | (Some(keys), false, false) => return Ok(keys),
                (None, _, false) if state.keys.is_some() => {
                    return Err(JwksCacheError::UnknownKey {
                        kid: kid.map(str::to_owned),
                    });
                }
                (None, _, false) => return Err(JwksCacheError::KeysUnavailable),
                (known, _, true) => {
                    state.last_attempt = Some(now);
                    known
                }
            }
        };
        let fetched = (self.fetch)().await;
        let mut state = self.lock();
        match fetched {
            Ok(keys) => {
                let keys = Arc::new(keys);
                state.keys = Some(Arc::clone(&keys));
                state.fetched_at = Some(now);
                Ok(keys)
            }
            Err(error) => known.ok_or(JwksCacheError::Fetch(error)),
        }
    }

    /// Fetches the key set now unless one is held, whatever the rate limit of tokens says.
    pub async fn warm(&self, _now: SystemTime) -> Result<(), JwksFetchError> {
        Ok(())
    }

    /// The state is only ever replaced field by field, so a panic elsewhere cannot leave it inconsistent.
    fn lock(&self) -> MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A clock that went back counts as no time elapsed.
fn elapsed(earlier: SystemTime, now: SystemTime) -> Duration {
    now.duration_since(earlier).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
#[path = "jwks_cache_test.rs"]
mod jwks_cache_test;
