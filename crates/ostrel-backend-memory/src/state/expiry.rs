use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use ostrel_backend::types::{Expired, ExpiryId, ExpiryKind, ExpirySubject};
use ostrel_proto::identifiers::{NodeId, Ts};

/// The claimable expiry index, one ordered index per expiry kind.
#[derive(Debug, Default)]
pub(crate) struct ExpiryState {
    indexes: BTreeMap<ExpiryKind, ExpiryIndex>,
}

/// The entries of one kind, ordered by when they are due, and each entry's due time by its id.
#[derive(Debug, Default)]
struct ExpiryIndex {
    by_due: BTreeSet<(Ts, ExpiryId)>,
    entries: BTreeMap<ExpiryId, Scheduled>,
}

#[derive(Debug)]
struct Scheduled {
    due_at: Ts,
    entry: Expired,
}

impl ExpiryIndex {
    fn set_due(&mut self, entry: Expired, due_at: Ts) {
        let id = entry.id().clone();
        if let Some(previous) = self.entries.insert(id.clone(), Scheduled { due_at, entry }) {
            self.by_due.remove(&(previous.due_at, id.clone()));
        }
        self.by_due.insert((due_at, id));
    }
}

impl ExpiryState {
    /// Adds the entry, or moves it to `due_at` if it exists.
    pub(crate) fn schedule(&mut self, entry: Expired, due_at: Ts) {
        self.indexes
            .entry(entry.kind())
            .or_default()
            .set_due(entry, due_at);
    }

    /// Moves an existing entry to `due_at` if that is earlier; an absent entry stays absent.
    pub(crate) fn bring_forward(&mut self, kind: ExpiryKind, id: &ExpiryId, due_at: Ts) {
        let Some(index) = self.indexes.get_mut(&kind) else {
            return;
        };
        let Some(scheduled) = index.entries.get(id) else {
            return;
        };
        if scheduled.due_at > due_at {
            let entry = scheduled.entry.clone();
            index.set_due(entry, due_at);
        }
    }

    /// Up to `batch` entries of `kind` due at `now`, earliest first, each hidden until `hidden_until`.
    pub(crate) fn claim(
        &mut self,
        kind: ExpiryKind,
        now: Ts,
        batch: NonZeroU32,
        hidden_until: Ts,
    ) -> Vec<Expired> {
        let Some(index) = self.indexes.get_mut(&kind) else {
            return Vec::new();
        };
        let due: Vec<Expired> = index
            .by_due
            .iter()
            .take_while(|(due_at, _)| *due_at <= now)
            .take(usize::try_from(batch.get()).unwrap_or(usize::MAX))
            .filter_map(|(_, id)| index.entries.get(id))
            .map(|scheduled| scheduled.entry.clone())
            .collect();
        for entry in &due {
            index.set_due(entry.clone(), hidden_until);
        }
        due
    }
}

/// The `NodeLease` entry of a node; a node has one, identified by its node id.
#[expect(
    clippy::expect_used,
    reason = "a node id is never empty text and a node subject is what a NodeLease entry is about"
)]
pub(crate) fn node_lease(node_id: NodeId) -> Expired {
    let id = ExpiryId::try_from(node_id.to_string()).expect("a node id is never empty");
    Expired::new(id, ExpiryKind::NodeLease, ExpirySubject::Node(node_id))
        .expect("a NodeLease entry is about a node")
}

#[cfg(test)]
#[path = "expiry_test.rs"]
mod expiry_test;
