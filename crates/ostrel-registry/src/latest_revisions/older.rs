//! The revisions older than the latest that calls still use, kept once known.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use ostrel_backend::types::RevisionNumber;
use ostrel_proto::identifiers::ContractPackage;

use super::LoadedRevision;

/// How many revisions a node remembers; the one remembered longest is forgotten first.
pub(super) const CAPACITY: usize = 256;

type Key = (ContractPackage, RevisionNumber);

/// What the node knows of a revision a call snapshotted: the loaded revision, or that it cannot be read
/// (the Backend no longer has it, or what it has does not load), which costs a Backend read only once.
pub(super) type Known = Option<Arc<LoadedRevision>>;

#[derive(Debug)]
pub(super) struct OlderRevisions {
    capacity: usize,
    known: BTreeMap<Key, Known>,
    remembered: VecDeque<Key>,
}

impl OlderRevisions {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            known: BTreeMap::new(),
            remembered: VecDeque::new(),
        }
    }

    pub(super) fn get(&self, key: &Key) -> Option<Known> {
        self.known.get(key).cloned()
    }

    /// Remembers what is known of `key` unless something already is, and gives what is remembered: a task
    /// that read the Backend while another did the same agrees with the one that finished first.
    pub(super) fn remember(&mut self, key: Key, known: Known) -> Known {
        if let Some(existing) = self.known.get(&key) {
            return existing.clone();
        }
        if self.known.len() >= self.capacity
            && let Some(oldest) = self.remembered.pop_front()
        {
            self.known.remove(&oldest);
        }
        self.remembered.push_back(key.clone());
        self.known.insert(key, known.clone());
        known
    }

    pub(super) fn clear(&mut self) {
        self.known.clear();
        self.remembered.clear();
    }

    pub(super) fn forget_package(&mut self, package: &ContractPackage) {
        self.known.retain(|(known, _), _| known != package);
        self.remembered.retain(|(known, _)| known != package);
    }

    pub(super) fn len(&self) -> usize {
        self.known.len()
    }
}

#[cfg(test)]
#[path = "older_test.rs"]
mod older_test;
