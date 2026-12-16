use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::instant_after;
use ostrel_backend::types::Ts;

use crate::DekPlain;

struct Entry {
    key: Arc<DekPlain>,
    expires_at: Option<Ts>,
    last_used: u64,
}

/// The plain DEKs a node holds for decrypting: least recently used out when full, and each out once its ttl
/// has passed since it was cached. A key leaves the cache by being dropped, which clears it once no caller
/// still holds it.
pub(crate) struct DekCache {
    max_entries: NonZeroUsize,
    ttl: Duration,
    tick: u64,
    entries: HashMap<String, Entry>,
}

impl DekCache {
    pub(crate) fn new(max_entries: NonZeroUsize, ttl: Duration) -> Self {
        Self {
            max_entries,
            ttl,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    pub(crate) fn get(&mut self, id: &str, now: Ts) -> Option<Arc<DekPlain>> {
        let expired = self
            .entries
            .get(id)
            .is_some_and(|entry| entry.expires_at.is_some_and(|expires_at| now >= expires_at));
        if expired {
            self.entries.remove(id);
            return None;
        }
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(id)?;
        entry.last_used = tick;
        Some(Arc::clone(&entry.key))
    }

    pub(crate) fn insert(&mut self, id: String, key: Arc<DekPlain>, now: Ts) {
        self.entries
            .retain(|_id, entry| entry.expires_at.is_none_or(|expires_at| now < expires_at));
        if !self.entries.contains_key(&id) && self.entries.len() >= self.max_entries.get() {
            let least_recent = self
                .entries
                .iter()
                .min_by_key(|(_id, entry)| entry.last_used)
                .map(|(id, _entry)| id.clone());
            if let Some(least_recent) = least_recent {
                self.entries.remove(&least_recent);
            }
        }
        self.tick += 1;
        self.entries.insert(
            id,
            Entry {
                key,
                expires_at: instant_after(now, self.ttl),
                last_used: self.tick,
            },
        );
    }
}

#[cfg(test)]
#[path = "dek_cache_test.rs"]
mod dek_cache_test;
