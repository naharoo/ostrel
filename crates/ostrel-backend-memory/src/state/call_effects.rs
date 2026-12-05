use ostrel_backend::types::{CallState, Channel, Event, ExpiryKind};
use ostrel_proto::identifiers::{AttemptRef, CallId, NodeId, Ts};

use super::State;
use super::expiry::{attempt_entry, call_entry};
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
const CALL_ENTRIES: [ExpiryKind; 3] = [
    ExpiryKind::Dispatch,
    ExpiryKind::Wait,
    ExpiryKind::CallDeadline,
];

impl State {
    pub(crate) fn apply_call_effects(&mut self, call_id: CallId, effects: CallEffects) {
        if let Some(queued) = effects.dequeued {
            self.expiry
                .remove(&attempt_entry(ExpiryKind::Queue, &queued.attempt_ref));
            self.queues.remove(&queued);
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
        if effects.deadline_handled {
            self.expiry
                .remove(&call_entry(ExpiryKind::CallDeadline, call_id));
        }
        if let Some(state) = effects.changed {
            if state.is_terminal() {
                for kind in CALL_ENTRIES {
                    self.expiry.remove(&call_entry(kind, call_id));
                }
            }
            if state.is_terminal()
                && let Some(settlement) = self.calls.dedup_settlement(&call_id)
            {
                self.dedup.settle(&settlement);
            }
            self.publish_call_changed(call_id, state);
        }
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
