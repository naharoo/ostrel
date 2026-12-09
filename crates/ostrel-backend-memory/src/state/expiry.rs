use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{ClaimId, Expired, ExpiryId, ExpiryKind, ExpirySubject};
use ostrel_proto::identifiers::{AttemptRef, Branch, CallId, NodeId, Ts};

/// The claimable expiry index, one ordered index per expiry kind.
#[derive(Debug, Default)]
pub(crate) struct ExpiryState {
    indexes: BTreeMap<ExpiryKind, ExpiryIndex>,
    claims: BTreeMap<(ExpiryKind, ClaimId), LiveClaim>,
}

/// A claim a reaper can repeat or release, for as long as its hold lasts.
#[derive(Debug)]
struct LiveClaim {
    batch: NonZeroU32,
    claim_ttl: Duration,
    hidden_until: Ts,
}

/// A claim id sent again with a batch or claim ttl other than the claim's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClaimIdReused;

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
    /// The repeatable claim that hides the entry, if one does: only that claim may return or release it.
    holder: Option<ClaimId>,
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
            holder: None,
        });
    }

    fn hide_until(&mut self, entry: Expired, hidden_until: Ts, holder: Option<ClaimId>) {
        self.insert(Scheduled {
            due_at: hidden_until,
            entry,
            claimed: true,
            holder,
        });
    }

    fn held_by(&self, holder: &ClaimId) -> Vec<Expired> {
        self.by_due
            .iter()
            .filter_map(|(_, id)| self.entries.get(id))
            .filter(|scheduled| scheduled.claimed && scheduled.holder.as_ref() == Some(holder))
            .map(|scheduled| scheduled.entry.clone())
            .collect()
    }

    fn due_at_most(&self, now: Ts, batch: NonZeroU32) -> Vec<Expired> {
        self.by_due
            .iter()
            .take_while(|(due_at, _)| *due_at <= now)
            .take(usize::try_from(batch.get()).unwrap_or(usize::MAX))
            .filter_map(|(_, id)| self.entries.get(id))
            .map(|scheduled| scheduled.entry.clone())
            .collect()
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
        let due = index.due_at_most(now, batch);
        for entry in &due {
            index.hide_until(entry.clone(), hidden_until, None);
        }
        due
    }

    /// [`claim`](Self::claim) that remembers itself under `claim_id` while its hold lasts. Sent again while
    /// the hold lasts, it returns the entries it still holds and changes nothing, so the hold stays where the
    /// first claim put it; once the hold has lapsed it is a claim like any other.
    pub(crate) fn claim_repeatable(
        &mut self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        now: Ts,
        batch: NonZeroU32,
        claim_ttl: Duration,
        hidden_until: Ts,
    ) -> Result<Vec<Expired>, ClaimIdReused> {
        self.claims.retain(|_, live| live.hidden_until > now);
        let key = (kind, claim_id);
        if let Some(live) = self.claims.get(&key) {
            if live.batch != batch || live.claim_ttl != claim_ttl {
                return Err(ClaimIdReused);
            }
            return Ok(self
                .indexes
                .get(&kind)
                .map(|index| index.held_by(&key.1))
                .unwrap_or_default());
        }
        let entries = match self.indexes.get_mut(&kind) {
            Some(index) => {
                let entries = index.due_at_most(now, batch);
                for entry in &entries {
                    index.hide_until(entry.clone(), hidden_until, Some(key.1.clone()));
                }
                entries
            }
            None => Vec::new(),
        };
        self.claims.insert(
            key,
            LiveClaim {
                batch,
                claim_ttl,
                hidden_until,
            },
        );
        Ok(entries)
    }

    /// Makes due at `now` the entries the live claim `claim_id` still holds, and forgets the claim.
    pub(crate) fn release(&mut self, kind: ExpiryKind, claim_id: &ClaimId, now: Ts) {
        let Some(live) = self.claims.remove(&(kind, claim_id.clone())) else {
            return;
        };
        if live.hidden_until <= now {
            return;
        }
        if let Some(index) = self.indexes.get_mut(&kind) {
            for entry in index.held_by(claim_id) {
                index.set_due(entry, now);
            }
        }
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
