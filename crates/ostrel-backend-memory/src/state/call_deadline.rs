use ostrel_backend::types::{
    CallState, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_proto::identifiers::{CallId, Ts};

use super::State;
use super::calls::DeadlineCompletion;
use super::expiry::{attempt_entry, call_entry};
use crate::error::MemoryBackendError;

impl State {
    /// Applies the deadline of a call none of whose attempts was claimed; every other resolution is not
    /// implemented yet.
    pub(crate) fn resolve(
        &mut self,
        resolve: &Resolve,
        now: Ts,
    ) -> Result<Transition, MemoryBackendError> {
        let not_implemented = MemoryBackendError::NotImplemented { method: "resolve" };
        let Some(call_id) = deadline_of_call(resolve) else {
            return Err(not_implemented);
        };
        match self.calls.complete_at_deadline(&call_id, now) {
            DeadlineCompletion::Stale => Ok(Transition::Stale),
            DeadlineCompletion::AttemptRunning => Err(not_implemented),
            DeadlineCompletion::Completed { queued } => {
                if let Some(queued) = queued {
                    self.expiry
                        .remove(&attempt_entry(ExpiryKind::Queue, &queued.attempt_ref));
                    self.queues.remove(&queued);
                }
                self.expiry
                    .remove(&call_entry(ExpiryKind::Dispatch, call_id));
                self.expiry
                    .remove(&call_entry(ExpiryKind::CallDeadline, call_id));
                self.publish_call_changed(call_id, CallState::Completed);
                Ok(Transition::Applied)
            }
        }
    }
}

/// The call whose deadline `resolve` reports as final, if that is what it reports.
fn deadline_of_call(resolve: &Resolve) -> Option<CallId> {
    match (&resolve.reason, &resolve.target, &resolve.next) {
        (ResolveReason::Deadline, ResolveTarget::Call(call_id), Next::Final) => Some(*call_id),
        _ => None,
    }
}

#[cfg(test)]
#[path = "call_deadline_test.rs"]
mod call_deadline_test;
