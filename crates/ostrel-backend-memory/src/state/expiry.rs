use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use ostrel_backend::types::{Expired, ExpiryId, ExpiryKind, ExpirySubject};
use ostrel_proto::identifiers::{AttemptRef, Branch, CallId, NodeId, Ts};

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
    /// Whether a claim hides the entry and nothing has moved it since: only then does an acknowledgement
    /// remove it.
    claimed: bool,
}

impl ExpiryIndex {
    fn remove(&mut self, id: &ExpiryId) {
        if let Some(removed) = self.entries.remove(id) {
            self.by_due.remove(&(removed.due_at, id.clone()));
        }
    }

    fn set_due(&mut self, entry: Expired, due_at: Ts) {
        self.insert(Scheduled {
            due_at,
            entry,
            claimed: false,
        });
    }

    fn hide_until(&mut self, entry: Expired, hidden_until: Ts) {
        self.insert(Scheduled {
            due_at: hidden_until,
            entry,
            claimed: true,
        });
    }

    fn insert(&mut self, scheduled: Scheduled) {
        let id = scheduled.entry.id().clone();
        let due_at = scheduled.due_at;
        if let Some(previous) = self.entries.insert(id.clone(), scheduled) {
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

    /// Removes the entry, if it exists, as the transition that makes it unnecessary.
    pub(crate) fn remove(&mut self, entry: &Expired) {
        if let Some(index) = self.indexes.get_mut(&entry.kind()) {
            index.remove(entry.id());
        }
    }

    /// Removes the claimed entries of `kind` with these ids whose subjects need no action. An entry that was
    /// moved or created again since its claim is left where that put it, and so is an unknown id.
    pub(crate) fn ack(&mut self, kind: ExpiryKind, ids: &[ExpiryId]) {
        if let Some(index) = self.indexes.get_mut(&kind) {
            for id in ids {
                if index
                    .entries
                    .get(id)
                    .is_some_and(|scheduled| scheduled.claimed)
                {
                    index.remove(id);
                }
            }
        }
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
            index.hide_until(entry.clone(), hidden_until);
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

/// The entry of `kind` about a call; a call has at most one of each kind, identified by its call id.
#[expect(
    clippy::expect_used,
    reason = "a call id is never empty text, and callers pass the kinds whose entries are about a call"
)]
pub(crate) fn call_entry(kind: ExpiryKind, call_id: CallId) -> Expired {
    let id = ExpiryId::try_from(call_id.to_string()).expect("a call id is never empty");
    Expired::new(id, kind, ExpirySubject::Call(call_id)).expect("the entry kind is about a call")
}

/// The entry of `kind` about a branch of a call; a branch has at most one of each kind, identified by `{call_id}/`
/// and the name of its branch, which is empty for a unicast call.
#[expect(
    clippy::expect_used,
    reason = "the id starts with a call id, so it is never empty, and callers pass the kinds whose entries are about a branch"
)]
pub(crate) fn branch_entry(kind: ExpiryKind, call_id: CallId, branch: &Branch) -> Expired {
    let id = ExpiryId::try_from(format!("{call_id}/{branch}"))
        .expect("a branch entry id starts with a call id");
    let branch = branch.clone();
    Expired::new(id, kind, ExpirySubject::Branch { call_id, branch })
        .expect("the entry kind is about a branch")
}

/// The entry of `kind` about an attempt, identified by `{call_id}/{branch}/{attempt}`.
#[expect(
    clippy::expect_used,
    reason = "the id starts with a call id, so it is never empty, and callers pass the kinds whose entries are about an attempt"
)]
pub(crate) fn attempt_entry(kind: ExpiryKind, attempt: &AttemptRef) -> Expired {
    let id = ExpiryId::try_from(format!(
        "{}/{}/{}",
        attempt.call_id, attempt.branch, attempt.attempt
    ))
    .expect("an attempt entry id starts with a call id");
    Expired::new(id, kind, ExpirySubject::Attempt(attempt.clone()))
        .expect("the entry kind is about an attempt")
}

#[cfg(test)]
#[path = "expiry_test.rs"]
mod expiry_test;
