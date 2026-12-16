use std::collections::{BTreeSet, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

/// How many assertions may be live in a node's cache at once.
pub const JTI_CACHE_CAPACITY: usize = 100_000;

/// Why a `jti` is not admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JtiRefusal {
    #[error("the assertion was presented before")]
    Replayed,
    #[error("the node holds as many live assertions as it may")]
    Full,
}

/// The `jti` of every assertion this node admitted, kept until the assertion's expiry: node-local, so an assertion
/// replayed at another node within its lifetime is not caught. The cache is bounded and refuses a new assertion
/// when full: evicting a live `jti` to make room would let the assertion it names be replayed.
#[derive(Debug)]
pub struct JtiCache {
    capacity: usize,
    state: Mutex<State>,
}

type Key = (String, String);

#[derive(Debug, Default)]
struct State {
    live: HashSet<Key>,
    by_expiry: BTreeSet<(SystemTime, Key)>,
}

impl Default for JtiCache {
    fn default() -> Self {
        Self::new()
    }
}

impl JtiCache {
    pub fn new() -> Self {
        Self::with_capacity(JTI_CACHE_CAPACITY)
    }

    /// A cache that holds `capacity` live assertions at most.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            state: Mutex::default(),
        }
    }

    /// Remembers the `jti` of `client_id`'s assertion until `expires_at`, unless it is held already or the cache is
    /// full. Whatever expired by `now` is forgotten first, so its slot is free.
    pub fn admit(
        &self,
        client_id: &str,
        jti: &str,
        expires_at: SystemTime,
        now: SystemTime,
    ) -> Result<(), JtiRefusal> {
        let mut state = self.lock();
        state.forget_expired(now);
        let key = (client_id.to_owned(), jti.to_owned());
        if state.live.contains(&key) {
            return Err(JtiRefusal::Replayed);
        }
        if state.live.len() >= self.capacity {
            return Err(JtiRefusal::Full);
        }
        state.by_expiry.insert((expires_at, key.clone()));
        state.live.insert(key);
        Ok(())
    }

    /// How many assertions are live at `now`.
    pub fn live(&self, now: SystemTime) -> usize {
        let mut state = self.lock();
        state.forget_expired(now);
        state.live.len()
    }

    /// The state is replaced entry by entry, so a panic elsewhere cannot leave it inconsistent.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn forget_expired(&mut self, now: SystemTime) {
        while let Some((expires_at, _key)) = self.by_expiry.first() {
            if *expires_at > now {
                break;
            }
            if let Some((_expires_at, key)) = self.by_expiry.pop_first() {
                self.live.remove(&key);
            }
        }
    }
}

#[cfg(test)]
#[path = "jti_cache_test.rs"]
mod jti_cache_test;
