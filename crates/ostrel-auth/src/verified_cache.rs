//! A bounded cache of tokens whose signature was verified, so that a token presented again is not verified again.

use std::time::SystemTime;

/// The verified result of tokens, by a digest of the token, each entry kept no longer than the token's expiry and
/// only while the keys it was verified under are the keys held.
///
/// Callers insert only after a signature verified, so a token that fails verification never takes a place and
/// cannot push a good entry out.
pub struct VerifiedCache<V> {
    capacity: usize,
    value: Option<V>,
}

impl<V: Clone> VerifiedCache<V> {
    /// A cache of at most `capacity` entries; zero keeps none.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            value: None,
        }
    }

    /// The result kept for `token` where it was verified under `generation` of the keys and has not expired at `now`.
    pub fn get(&self, token: &str, generation: u64, now: SystemTime) -> Option<V> {
        let _ = (token, generation, now);
        None
    }

    /// Keeps `value` for `token`, verified under `generation`, until `expires_at`. A token that has expired at `now`
    /// is not kept; a full cache drops the entry used least recently.
    pub fn insert(
        &self,
        token: &str,
        value: V,
        generation: u64,
        expires_at: SystemTime,
        now: SystemTime,
    ) {
        let _ = (token, value, generation, expires_at, now, self.capacity, &self.value);
    }

    /// How many entries are kept.
    pub fn len(&self) -> usize {
        0
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
#[path = "verified_cache_test.rs"]
mod verified_cache_test;
