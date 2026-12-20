//! The revisions older than the latest that calls still use, kept once known.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use ostrel_backend::types::RevisionNumber;
use ostrel_gateway_proto::identifiers::ContractPackage;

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
    /// How many times what is remembered was dropped as a whole or for a contract, so that a read the Backend
    /// answered after a drop is told from one that began after it.
    generation: u64,
}

impl OlderRevisions {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            known: BTreeMap::new(),
            remembered: VecDeque::new(),
            generation: 0,
        }
    }

    /// What a read of the Backend is stamped with when it begins, to be given back to [`Self::remember`].
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn get(&self, key: &Key) -> Option<Known> {
        self.known.get(key).cloned()
    }

    /// Remembers what is known of `key` unless something already is, and gives what is remembered: a task
    /// that read the Backend while another did the same agrees with the one that finished first. What a read
    /// that began before the last drop answered is given back and not remembered: the drop forgot the contract,
    /// and the answer may be what it forgot.
    pub(super) fn remember(&mut self, key: Key, known: Known, read_began_at: u64) -> Known {
        if let Some(existing) = self.known.get(&key) {
            return existing.clone();
        }
        if read_began_at != self.generation {
            return known;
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
        self.generation += 1;
        self.known.clear();
        self.remembered.clear();
    }

    pub(super) fn forget_package(&mut self, package: &ContractPackage) {
        self.generation += 1;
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
