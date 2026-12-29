//! A bounded cache of tokens whose signature was verified, so that a token presented again is not verified again.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use ring::digest::{SHA256, digest};

type Digest = [u8; 32];

/// The verified result of tokens, by a digest of the token, each entry kept no longer than the token's expiry and
/// only while the keys it was verified under are the keys held.
///
/// Callers insert only after a signature verified, so a token that fails verification never takes a place and
/// cannot push a good entry out.
pub struct VerifiedCache<V> {
    capacity: usize,
    state: Mutex<State<V>>,
}

struct State<V> {
    entries: HashMap<Digest, Entry<V>>,
    clock: u64,
}

struct Entry<V> {
    value: V,
    generation: u64,
    expires_at: SystemTime,
    used: u64,
}

impl<V: Clone> VerifiedCache<V> {
    /// A cache of at most `capacity` entries; zero keeps none.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            state: Mutex::new(State {
                entries: HashMap::new(),
                clock: 0,
            }),
        }
    }

    /// The result kept for `token` where it was verified under `generation` of the keys and has not expired at `now`.
    pub fn get(&self, token: &str, generation: u64, now: SystemTime) -> Option<V> {
        if self.capacity == 0 {
            return None;
        }
        let key = digest_of(token);
        let mut state = self.state();
        state.clock += 1;
        let used = state.clock;
        let entry = state.entries.get_mut(&key)?;
        if entry.generation == generation && now < entry.expires_at {
            entry.used = used;
            return Some(entry.value.clone());
        }
        state.entries.remove(&key);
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
        if self.capacity == 0 || expires_at <= now {
            return;
        }
        let key = digest_of(token);
        let mut state = self.state();
        state.clock += 1;
        let used = state.clock;
        if !state.entries.contains_key(&key) && state.entries.len() >= self.capacity {
            // Only tokens that verified are inserted, so the entries scanned here number at most `capacity`, which
            // validation bounds.
            let oldest = state
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                state.entries.remove(&oldest);
            }
        }
        state.entries.insert(
            key,
            Entry {
                value,
                generation,
                expires_at,
                used,
            },
        );
    }

    /// How many entries are kept.
    pub fn len(&self) -> usize {
        self.state().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn state(&self) -> MutexGuard<'_, State<V>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<V> std::fmt::Debug for VerifiedCache<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedCache")
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

fn digest_of(token: &str) -> Digest {
    let mut key = [0; 32];
    key.copy_from_slice(digest(&SHA256, token.as_bytes()).as_ref());
    key
}

#[cfg(test)]
#[path = "verified_cache_test.rs"]
mod verified_cache_test;
