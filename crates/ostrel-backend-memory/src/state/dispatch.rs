use ostrel_backend::types::{
    CallState, Channel, DispatchSpec, Event, ExpiryKind, Target, Transition,
};
use ostrel_proto::identifiers::{CallId, Ts};

use super::State;
use super::calls::QueueCallError;
use super::expiry::{attempt_entry, branch_entry, call_entry};

impl State {
    /// Enqueues the invocation of an `ADMITTED`, `WAITING` or `BACKOFF` call, swapping its `Dispatch` watchdog,
    /// `Wait` and `RetryDue` entries for a `Queue` entry.
    pub(crate) fn dispatch(
        &mut self,
        call_id: &CallId,
        spec: &DispatchSpec,
        now: Ts,
    ) -> Result<Transition, QueueCallError> {
        let before = self.calls.observe(call_id);
        let Some(invocation) = self.calls.queue(call_id, spec)? else {
            return Ok(Transition::Stale);
        };
        self.expiry
            .remove(&call_entry(ExpiryKind::Dispatch, *call_id));
        self.expiry.remove(&call_entry(ExpiryKind::Wait, *call_id));
        self.expiry
            .remove(&branch_entry(ExpiryKind::RetryDue, *call_id));
        self.expiry.schedule(
            attempt_entry(ExpiryKind::Queue, &invocation.attempt_ref),
            spec.queue_expires_at,
        );
        let queue_group = invocation.group.clone();
        self.notifications.publish(
            &Channel::Queue {
                op: invocation.op.clone(),
                group: queue_group.clone(),
            },
            &Event::Enqueued {
                op: invocation.op.clone(),
                group: queue_group,
            },
        );
        self.publish_call_changed(*call_id, CallState::Queued);
        let allowed_groups = match &spec.target {
            Target::Unassigned { allowed_groups } => allowed_groups.clone(),
            Target::Group { .. } | Target::Broadcast { .. } => None,
        };
        self.queues.enqueue(
            invocation,
            spec.queue_expires_at,
            spec.avoid_session.clone(),
            allowed_groups,
            now,
        );
        Ok(self
            .calls
            .moved_since(call_id, before.as_ref())
            .map_or(Transition::Stale, Transition::Applied))
    }

    pub(crate) fn publish_call_changed(&mut self, call_id: CallId, state: CallState) {
        self.notifications.publish(
            &Channel::Call(call_id),
            &Event::CallChanged { call_id, state },
        );
    }
}

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod dispatch_test;
