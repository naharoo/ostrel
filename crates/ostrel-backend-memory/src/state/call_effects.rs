use ostrel_backend::types::{CallState, Channel, Event, ExpiryKind, InstancePreference};
use ostrel_gateway_proto::identifiers::{AttemptRef, Branch, CallId};
use ostrel_values::{NodeId, Ts};

use super::State;
use super::expiry::{attempt_entry, branch_entry, call_entry};
use super::queues::QueuedInvocation;

/// What a transition of one call releases or announces beyond the call's own record: its queued invocation,
/// its attempts' expiry entries, its own expiry entries and its notifications.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct CallEffects {
    /// The invocation the call had queued, now stale.
    pub(crate) dequeued: Option<QueuedInvocation>,
    /// Attempts that became stopping.
    pub(crate) stopped: Vec<StoppedAttempt>,
    /// Cancels to send to the nodes of attempts that are stopping, newly or for a later reason.
    pub(crate) cancels: Vec<CancelNotice>,
    /// Attempts that ended.
    pub(crate) ended: Vec<AttemptRef>,
    /// The call deadline was applied, so its `CallDeadline` entry has done its job.
    pub(crate) deadline_handled: bool,
    /// The call's state, when the transition changed something its watchers see.
    pub(crate) changed: Option<CallState>,
    /// An invocation the transition queued, which any responder of its group may claim.
    pub(crate) enqueue: Option<Enqueue>,
    /// When the call's next attempt is due, once the transition sent it to `BACKOFF`.
    pub(crate) schedule_retry: Option<Ts>,
    /// The call no longer backs off, so its `RetryDue` entry has done its job.
    pub(crate) cancel_retry: bool,
    /// What the transition does to the branches of a Broadcast, each of which releases and announces as a
    /// unicast call does; a unicast call has none.
    pub(crate) branches: Vec<(Branch, CallEffects)>,
}

/// An invocation to queue, with its queue expiry and the time it was enqueued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Enqueue {
    pub(crate) invocation: QueuedInvocation,
    pub(crate) expires_at: Ts,
    pub(crate) enqueued_at: Ts,
    pub(crate) prefer: Option<InstancePreference>,
}

impl CallEffects {
    /// What `later` releases and announces as well, after this: its state change, if any, is the call's latest.
    pub(crate) fn absorb(&mut self, later: Self) {
        self.dequeued = later.dequeued.or(self.dequeued.take());
        self.stopped.extend(later.stopped);
        self.cancels.extend(later.cancels);
        self.ended.extend(later.ended);
        self.deadline_handled |= later.deadline_handled;
        self.changed = later.changed.or(self.changed);
        self.enqueue = later.enqueue.or(self.enqueue.take());
        self.schedule_retry = later.schedule_retry.or(self.schedule_retry);
        self.cancel_retry |= later.cancel_retry;
        self.branches.extend(later.branches);
    }
}

/// An attempt that became stopping, and when its stop grace ends, if the call has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoppedAttempt {
    pub(crate) attempt_ref: AttemptRef,
    pub(crate) stop_grace_due: Option<Ts>,
}

/// A `CancelAttempt` for the node holding the attempt's Session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CancelNotice {
    pub(crate) attempt_ref: AttemptRef,
    pub(crate) node_id: NodeId,
    pub(crate) reason: String,
}

/// The attempt timers a stopping attempt no longer runs; its lease runs on.
const STOPPED_TIMERS: [ExpiryKind; 2] = [ExpiryKind::AttemptTimeout, ExpiryKind::Progress];

/// Every entry an attempt can have.
const ATTEMPT_ENTRIES: [ExpiryKind; 4] = [
    ExpiryKind::AttemptLease,
    ExpiryKind::AttemptTimeout,
    ExpiryKind::Progress,
    ExpiryKind::StopGrace,
];

/// The entries about a call itself, none of which a completed call needs.
const CALL_ENTRIES: [ExpiryKind; 4] = [
    ExpiryKind::Dispatch,
    ExpiryKind::Wait,
    ExpiryKind::CallDeadline,
    ExpiryKind::StreamIdle,
];

impl State {
    pub(crate) fn apply_call_effects(&mut self, call_id: CallId, mut effects: CallEffects) {
        for (branch, branch_effects) in std::mem::take(&mut effects.branches) {
            self.apply_branch_effects(call_id, &branch, branch_effects);
        }
        self.apply_branch_effects(call_id, &Branch::Unicast, effects);
    }

    /// Applies what a transition of one branch releases and announces: its queued invocation, the entries of its
    /// attempts and its retry, and the state change of the call it is of.
    fn apply_branch_effects(&mut self, call_id: CallId, branch: &Branch, effects: CallEffects) {
        if let Some(queued) = effects.dequeued {
            self.expiry
                .remove(&attempt_entry(ExpiryKind::Queue, &queued.attempt_ref));
            self.queues.remove(&queued);
        }
        if effects.cancel_retry {
            self.expiry
                .remove(&branch_entry(ExpiryKind::RetryDue, call_id, branch));
        }
        for stopped in effects.stopped {
            self.remove_attempt_entries(&stopped.attempt_ref, &STOPPED_TIMERS);
            if let Some(due) = stopped.stop_grace_due {
                self.expiry.schedule(
                    attempt_entry(ExpiryKind::StopGrace, &stopped.attempt_ref),
                    due,
                );
            }
        }
        for ended in &effects.ended {
            self.remove_attempt_entries(ended, &ATTEMPT_ENTRIES);
            self.places.leave(ended);
        }
        for notice in effects.cancels {
            self.notifications.publish(
                &Channel::Node(notice.node_id),
                &Event::CancelAttempt {
                    attempt: notice.attempt_ref,
                    reason: notice.reason,
                },
            );
        }
        if let Some(enqueue) = effects.enqueue {
            self.enqueue(enqueue);
        }
        if let Some(due) = effects.schedule_retry {
            for kind in [ExpiryKind::Dispatch, ExpiryKind::Wait] {
                self.expiry.remove(&call_entry(kind, call_id));
            }
            self.expiry
                .schedule(branch_entry(ExpiryKind::RetryDue, call_id, branch), due);
        }
        if effects.deadline_handled {
            self.expiry
                .remove(&call_entry(ExpiryKind::CallDeadline, call_id));
        }
        if let Some(state) = effects.changed {
            if state.is_terminal() {
                for kind in CALL_ENTRIES {
                    self.expiry.remove(&call_entry(kind, call_id));
                }
                self.expiry
                    .remove(&branch_entry(ExpiryKind::RetryDue, call_id, branch));
            }
            if state.is_terminal()
                && let Some(settlement) = self.calls.dedup_settlement(&call_id)
            {
                self.dedup.settle(&settlement);
            }
            self.publish_call_changed(call_id, state);
        }
    }

    /// Queues the invocation a transition made, with its `Queue` entry, and announces it to its group.
    fn enqueue(&mut self, enqueue: Enqueue) {
        let Enqueue {
            invocation,
            expires_at,
            enqueued_at,
            prefer,
        } = enqueue;
        self.expiry.schedule(
            attempt_entry(ExpiryKind::Queue, &invocation.attempt_ref),
            expires_at,
        );
        let group = invocation.group.clone();
        self.notifications.publish(
            &Channel::Queue {
                op: invocation.op.clone(),
                group: group.clone(),
            },
            &Event::Enqueued {
                op: invocation.op.clone(),
                group,
            },
        );
        self.queues
            .enqueue(invocation, expires_at, None, None, prefer, enqueued_at);
    }

    fn remove_attempt_entries(&mut self, attempt_ref: &AttemptRef, kinds: &[ExpiryKind]) {
        for kind in kinds {
            self.expiry.remove(&attempt_entry(*kind, attempt_ref));
        }
    }
}

#[cfg(test)]
#[path = "call_effects_test.rs"]
mod call_effects_test;
