use ostrel_backend::types::{
    CallState, Channel, DispatchSpec, Event, ExpiryKind, Target, Transition,
};
use ostrel_gateway_proto::identifiers::{Branch, CallId};
use ostrel_values::Ts;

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
        let to_every_group = match &spec.target {
            Target::Broadcast { .. } => true,
            Target::Group { branch, .. } => *branch != Branch::Unicast,
            Target::Unassigned { .. } => false,
        };
        if spec.prefer.is_some() && to_every_group {
            return Err(QueueCallError::PreferenceOnBroadcast { call_id: *call_id });
        }
        if self.calls.dispatch_is_untimely(call_id, spec, now) {
            return Ok(Transition::Stale);
        }
        let before = self.calls.observe(call_id);
        let Some(invocations) = self.calls.queue(call_id, spec, now)? else {
            return Ok(Transition::Stale);
        };
        self.drop_dispatch_entries(call_id);
        let allowed_groups = match &spec.target {
            Target::Unassigned { allowed_groups, .. } => allowed_groups.clone(),
            Target::Group { .. } | Target::Broadcast { .. } => None,
        };
        for invocation in invocations {
            if let Target::Group { branch, .. } = &spec.target {
                self.expiry
                    .remove(&branch_entry(ExpiryKind::RetryDue, *call_id, branch));
            } else {
                self.expiry.remove(&branch_entry(
                    ExpiryKind::RetryDue,
                    *call_id,
                    &Branch::Unicast,
                ));
            }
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
            self.queues.enqueue(
                invocation,
                spec.queue_expires_at,
                spec.avoid_session.clone(),
                allowed_groups.clone(),
                spec.prefer.clone(),
                now,
            );
        }
        self.publish_call_changed(*call_id, CallState::Queued);
        Ok(self
            .calls
            .moved_since(call_id, before.as_ref())
            .map_or(Transition::Stale, Transition::Applied))
    }

    /// Removes the entries that watched for the dispatch the call has now had: its `Dispatch` watchdog and its
    /// `Wait`.
    pub(crate) fn drop_dispatch_entries(&mut self, call_id: &CallId) {
        self.expiry
            .remove(&call_entry(ExpiryKind::Dispatch, *call_id));
        self.expiry.remove(&call_entry(ExpiryKind::Wait, *call_id));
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
