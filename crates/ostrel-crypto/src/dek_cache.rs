use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::instant_after;
use ostrel_backend::types::Ts;

use crate::DekPlain;

struct Entry {
    key: Arc<DekPlain>,
    expiry: Option<(Ts, u64)>,
    last_used: u64,
}

/// The plain DEKs a node holds for decrypting: least recently used out when full, and each out once its ttl
/// has passed since it was cached, whichever id is read or inserted when it has. A key leaves the cache by
/// being dropped, which clears it once no caller still holds it.
pub(crate) struct DekCache {
    max_entries: NonZeroUsize,
    ttl: Duration,
    tick: u64,
    entries: HashMap<String, Entry>,
    by_expiry: BTreeMap<(Ts, u64), String>,
}

impl DekCache {
    pub(crate) fn new(max_entries: NonZeroUsize, ttl: Duration) -> Self {
        Self {
            max_entries,
            ttl,
            tick: 0,
            entries: HashMap::new(),
            by_expiry: BTreeMap::new(),
        }
    }

    /// Drops every key whose ttl has passed.
    pub(crate) fn evict_expired(&mut self, now: Ts) {
        while let Some(entry) = self.by_expiry.first_entry()
            && entry.key().0 <= now
        {
            let id = entry.remove();
            self.entries.remove(&id);
        }
    }

    fn remove(&mut self, id: &str) {
        if let Some(entry) = self.entries.remove(id)
            && let Some(expiry) = entry.expiry
        {
            self.by_expiry.remove(&expiry);
        }
    }

    pub(crate) fn get(&mut self, id: &str, now: Ts) -> Option<Arc<DekPlain>> {
        self.evict_expired(now);
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(id)?;
        entry.last_used = tick;
        Some(Arc::clone(&entry.key))
    }

    pub(crate) fn insert(&mut self, id: String, key: Arc<DekPlain>, now: Ts) {
        self.evict_expired(now);
        self.remove(&id);
        if self.entries.len() >= self.max_entries.get() {
            let least_recent = self
                .entries
                .iter()
                .min_by_key(|(_id, entry)| entry.last_used)
                .map(|(id, _entry)| id.clone());
            if let Some(least_recent) = least_recent {
                self.remove(&least_recent);
            }
        }
        self.tick += 1;
        let expiry = instant_after(now, self.ttl).map(|expires_at| (expires_at, self.tick));
        if let Some(expiry) = expiry {
            self.by_expiry.insert(expiry, id.clone());
        }
        self.entries.insert(
            id,
            Entry {
                key,
                expiry,
                last_used: self.tick,
            },
        );
    }
}

#[cfg(test)]
#[path = "dek_cache_test.rs"]
mod dek_cache_test;
