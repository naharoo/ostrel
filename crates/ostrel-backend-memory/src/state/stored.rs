use std::collections::BTreeSet;

use ostrel_backend::types::{
    AttemptRecord, CallRecord, CallState, CallSummary, CancelMark, CancelResult, Completion, Moved,
    NewCall, Next, StoredResult,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Outcome};
use ostrel_values::Ts;

use super::call_effects::CallEffects;
use super::call_snapshot::CallSnapshot;
use super::dedup::Settlement;
use super::outcomes::ReportedResult;
use super::stored_broadcast::StoredBroadcast;
use super::stored_call::{
    AttemptEnd, AttemptStop, Observed, Renewal, Renewed, ReselectRefusal, StoredCall, Waited,
};

/// A call as stored: a unicast call, which is its one branch, or a Broadcast, which has one branch per group.
#[derive(Debug)]
pub(crate) enum Stored {
    Unicast(Box<StoredCall>),
    Broadcast(Box<StoredBroadcast>),
}

/// Where a call and its attempts were before a transition, to tell what the transition moved.
#[derive(Debug, Clone)]
pub(crate) enum Seen {
    One(Observed),
    Many {
        state: CallState,
        branches: Vec<Observed>,
    },
}

impl Stored {
    pub(crate) fn admit(call: NewCall, snapshot: CallSnapshot, deadline: Ts, now: Ts) -> Self {
        if snapshot.dispatch == ostrel_gateway_proto::ostrel::Dispatch::Broadcast {
            Self::Broadcast(Box::new(StoredBroadcast::new(
                call, snapshot, deadline, now,
            )))
        } else {
            Self::Unicast(Box::new(StoredCall::new(call, snapshot, deadline, now)))
        }
    }

    pub(crate) fn deadline(&self) -> Ts {
        match self {
            Self::Unicast(stored) => stored.deadline(),
            Self::Broadcast(stored) => stored.deadline(),
        }
    }

    pub(crate) fn admitted(&self) -> &NewCall {
        match self {
            Self::Unicast(stored) => stored.admitted(),
            Self::Broadcast(stored) => stored.admitted(),
        }
    }

    pub(crate) fn snapshot(&self) -> &CallSnapshot {
        match self {
            Self::Unicast(stored) => stored.snapshot(),
            Self::Broadcast(stored) => stored.snapshot(),
        }
    }

    /// Whether the call is a unicast call of an exchange pattern that streams.
    pub(crate) fn is_streaming(&self) -> bool {
        match self {
            Self::Unicast(stored) => stored.is_streaming(),
            Self::Broadcast(_) => false,
        }
    }

    /// Whether a pending outcome says the call is ending already.
    pub(crate) fn is_ending(&self) -> bool {
        match self {
            Self::Unicast(stored) => stored.is_ending(),
            Self::Broadcast(_) => false,
        }
    }

    pub(crate) fn end_stream(&mut self, source: &Outcome, reason: &str, now: Ts) -> CallEffects {
        match self {
            Self::Unicast(stored) => stored.end_stream(source, reason, now),
            Self::Broadcast(_) => CallEffects::default(),
        }
    }

    pub(crate) fn state(&self) -> CallState {
        match self {
            Self::Unicast(stored) => stored.state(),
            Self::Broadcast(stored) => stored.state(),
        }
    }

    pub(crate) fn summary(&self) -> CallSummary {
        match self {
            Self::Unicast(stored) => stored.summary(),
            Self::Broadcast(stored) => stored.summary(),
        }
    }

    pub(crate) fn record(&self) -> CallRecord {
        match self {
            Self::Unicast(stored) => stored.record(),
            Self::Broadcast(stored) => stored.record(),
        }
    }

    pub(crate) fn observe(&self) -> Seen {
        match self {
            Self::Unicast(stored) => Seen::One(stored.observe()),
            Self::Broadcast(stored) => stored.observe(),
        }
    }

    pub(crate) fn moved_since(&self, before: &Seen) -> Moved {
        match (self, before) {
            (Self::Unicast(stored), Seen::One(observed)) => stored.moved_since(observed),
            (Self::Unicast(stored), Seen::Many { .. }) => stored.replayed_move(),
            (Self::Broadcast(stored), before) => stored.moved_since(before),
        }
    }

    pub(crate) fn replayed_move(&self) -> Moved {
        match self {
            Self::Unicast(stored) => stored.replayed_move(),
            Self::Broadcast(stored) => stored.standing_move(),
        }
    }

    pub(crate) fn dedup_settlement(&self) -> Option<Settlement> {
        match self {
            Self::Unicast(stored) => stored.dedup_settlement(),
            Self::Broadcast(stored) => stored.dedup_settlement(),
        }
    }

    /// When the call completed; none while it runs, and for a Broadcast, which has no channels to keep.
    pub(crate) fn completed_at(&self) -> Option<Ts> {
        match self {
            Self::Unicast(stored) => stored.completed_at(),
            Self::Broadcast(_) => None,
        }
    }

    pub(crate) fn is_expired(&self, now: Ts) -> bool {
        match self {
            Self::Unicast(stored) => stored.is_expired(now),
            Self::Broadcast(stored) => stored.is_expired(now),
        }
    }

    pub(crate) fn result(&self) -> Option<StoredResult> {
        match self {
            Self::Unicast(stored) => stored.result(),
            Self::Broadcast(stored) => stored.result(),
        }
    }

    pub(crate) fn branch_results(&self, excluded: &BTreeSet<String>) -> Vec<BranchResult> {
        match self {
            Self::Unicast(_) => Vec::new(),
            Self::Broadcast(stored) => stored.branch_results(excluded),
        }
    }

    pub(crate) fn drop_result(&mut self) -> bool {
        match self {
            Self::Unicast(stored) => stored.drop_result(),
            Self::Broadcast(stored) => stored.drop_result(),
        }
    }

    /// The call that holds the attempt's branch: a unicast call itself, else the Broadcast's branch.
    pub(crate) fn engine(&self, branch: &Branch) -> Option<&StoredCall> {
        match self {
            Self::Unicast(stored) => (stored.branch() == branch).then_some(&**stored),
            Self::Broadcast(stored) => stored.branch(branch),
        }
    }

    pub(crate) fn engine_mut(&mut self, branch: &Branch) -> Option<&mut StoredCall> {
        match self {
            Self::Unicast(stored) => (stored.branch() == branch).then_some(&mut **stored),
            Self::Broadcast(stored) => stored.branch_mut(branch),
        }
    }

    pub(crate) fn wait(&mut self, until: Ts, due: Ts) -> Waited {
        match self {
            Self::Unicast(stored) => stored.wait(until, due),
            Self::Broadcast(stored) => stored.wait(until, due),
        }
    }

    pub(crate) fn expire_wait(&mut self, next: &Next, now: Ts) -> Option<CallEffects> {
        match self {
            Self::Unicast(stored) => stored.expire_wait(next, now),
            Self::Broadcast(stored) => stored.expire_wait(next, now),
        }
    }

    pub(crate) fn fail_unclaimed(
        &mut self,
        attempt: AttemptNumber,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        match self {
            Self::Unicast(stored) => stored.fail_unclaimed(attempt, source, next, now),
            Self::Broadcast(stored) => stored.fail_unclaimed(attempt, source, next, now),
        }
    }

    /// Fails the running call as a whole; `None` for one with no live attempt.
    pub(crate) fn fail(&mut self, source: &Outcome, next: &Next, now: Ts) -> Option<CallEffects> {
        match self {
            Self::Unicast(stored) => stored
                .has_live_attempt()
                .then(|| stored.fail(source, next, now))
                .flatten(),
            Self::Broadcast(_) => None,
        }
    }

    /// Fails the unclaimed `attempt` of the branch `branch`, if it is the branch's current one and the branch
    /// backs off for it before the deadline. The unicast branch of a call is failed as the call is.
    pub(crate) fn fail_branch(
        &mut self,
        branch: &Branch,
        attempt: AttemptNumber,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        match (&mut *self, branch) {
            (Self::Broadcast(stored), Branch::Group(_)) => {
                stored.fail_branch(branch, attempt, source, next, now)
            }
            (Self::Unicast(_), Branch::Unicast) => self.fail(source, next, now),
            (Self::Broadcast(_), Branch::Unicast) | (Self::Unicast(_), Branch::Group(_)) => None,
        }
    }

    pub(crate) fn expire_queued(
        &mut self,
        attempt_ref: &AttemptRef,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        match self {
            Self::Unicast(stored) => stored.expire_queued(attempt_ref, source, next, now),
            Self::Broadcast(stored) => stored.expire_queued(attempt_ref, source, next, now),
        }
    }

    pub(crate) fn reselect(
        &mut self,
        attempt_ref: &AttemptRef,
        group: &GroupName,
        queue_expires_at: Ts,
        now: Ts,
    ) -> Result<Option<CallEffects>, ReselectRefusal> {
        match self {
            Self::Unicast(stored) => stored.reselect(attempt_ref, group, queue_expires_at, now),
            Self::Broadcast(_) => Ok(None),
        }
    }

    pub(crate) fn complete_result(
        &mut self,
        attempt_ref: &AttemptRef,
        reported: ReportedResult,
        next: &Next,
        now: Ts,
    ) -> (Completion, CallEffects) {
        match self {
            Self::Unicast(stored) => stored.complete_result(attempt_ref, reported, next, now),
            Self::Broadcast(stored) => stored.complete_result(attempt_ref, reported, next, now),
        }
    }

    pub(crate) fn end_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        end: &AttemptEnd,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        match self {
            Self::Unicast(stored) => stored.end_attempt(attempt_ref, end, next, now),
            Self::Broadcast(stored) => stored.end_attempt(attempt_ref, end, next, now),
        }
    }

    pub(crate) fn stop_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        stop: &AttemptStop,
        now: Ts,
    ) -> Option<CallEffects> {
        match self {
            Self::Unicast(stored) => stored.stop_attempt(attempt_ref, stop, now),
            Self::Broadcast(stored) => stored.stop_attempt(attempt_ref, stop, now),
        }
    }

    pub(crate) fn renew(
        &mut self,
        attempt_ref: &AttemptRef,
        renewal: &Renewal,
        holds: &dyn Fn(&AttemptRecord) -> bool,
        now: Ts,
    ) -> Renewed {
        match self {
            Self::Unicast(stored) => stored.renew(attempt_ref, renewal, holds, now),
            Self::Broadcast(stored) => stored.renew(attempt_ref, renewal, holds, now),
        }
    }

    pub(crate) fn cancel(&mut self, mark: CancelMark, now: Ts) -> (CancelResult, CallEffects) {
        match self {
            Self::Unicast(stored) => stored.cancel(mark, now),
            Self::Broadcast(stored) => stored.cancel(mark, now),
        }
    }
}

#[cfg(test)]
#[path = "stored_test.rs"]
mod stored_test;
