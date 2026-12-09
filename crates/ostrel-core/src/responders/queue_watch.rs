//! A registration is woken when a call is queued for it, instead of at its next poll.

use std::fmt;
use std::task::{Context, Poll};
use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_backend::types::{Event, EventStream, QueueGroup};
use ostrel_proto::identifiers::{GroupName, OpId};

use crate::subscriptions::Subscriptions;

/// The notifications of the queues one registration claims from: its group's queue and the unassigned queue of
/// each of its ops. A hint only: a Backend that publishes none, a subscription it refuses or ends, and a
/// notification that is lost leave the registration to the poll, which is what makes it converge.
pub struct QueueWatch {
    group: GroupName,
    ops: Vec<OpId>,
    events: Option<EventStream>,
}

impl fmt::Debug for QueueWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueueWatch")
            .field("group", &self.group)
            .field("ops", &self.ops)
            .finish_non_exhaustive()
    }
}

impl QueueWatch {
    /// How long a registration waits for the Backend to subscribe it before it goes without: a hint is never
    /// worth a stalled registration.
    pub const OPEN_BOUND: Duration = Duration::from_millis(250);

    /// The most notifications one poll reads: a subscription that never runs dry gives the rest of the
    /// Session's work a turn, and the poll asks to be polled again.
    pub const READ_PER_POLL: usize = 64;

    /// Subscribes to the queues of `ops` for `group`, for at most [`Self::OPEN_BOUND`]. `None` where the
    /// Backend publishes nothing or does not subscribe the registration in time. Open it before the
    /// registration reaches the Backend, so a call queued right after cannot be missed.
    pub async fn open(
        backend: &dyn Backend,
        subscriptions: &Subscriptions,
        group: &GroupName,
        ops: &[OpId],
    ) -> Option<Self> {
        let channels: Vec<_> = ops
            .iter()
            .flat_map(|op| subscriptions.of_registration(op, group))
            .collect();
        if channels.is_empty() {
            return None;
        }
        match tokio::time::timeout(Self::OPEN_BOUND, backend.subscribe(&channels)).await {
            Ok(Ok(events)) => {
                tracing::debug!(%group, "a registration's queue watch is open");
                Some(Self::from_events(group.clone(), ops.to_vec(), events))
            }
            Ok(Err(error)) => {
                tracing::debug!(%error, %group, "no notifications for the queues of a registration; it polls");
                None
            }
            Err(_elapsed) => {
                tracing::debug!(%group, "the Backend did not subscribe a registration in time; it polls");
                None
            }
        }
    }

    /// A watch fed by `events`, of which it reads the ones that queue a call for `group` or for no group yet
    /// among `ops`.
    pub fn from_events(group: GroupName, ops: Vec<OpId>, events: EventStream) -> Self {
        Self {
            group,
            ops,
            events: Some(events),
        }
    }

    /// Ready once a call was queued for the registration, having read every notification that waits, so that a
    /// burst of calls wakes it once and one claim takes them all, up to [`Self::READ_PER_POLL`] of them; pending
    /// while nothing was and once the subscription has ended.
    pub fn poll_enqueued(&mut self, context: &mut Context<'_>) -> Poll<()> {
        let mut queued = false;
        for _ in 0..Self::READ_PER_POLL {
            let Some(events) = self.events.as_mut() else {
                return Self::readiness(queued);
            };
            match events.as_mut().poll_next(context) {
                Poll::Ready(Some(event)) => queued |= self.queues_for_it(&event),
                Poll::Ready(None) => self.events = None,
                Poll::Pending => return Self::readiness(queued),
            }
        }
        context.waker().wake_by_ref();
        Self::readiness(queued)
    }

    fn readiness(queued: bool) -> Poll<()> {
        if queued {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn queues_for_it(&self, event: &Event) -> bool {
        let Event::Enqueued { op, group } = event else {
            return false;
        };
        self.ops.contains(op)
            && match group {
                QueueGroup::Group(queue) => *queue == self.group,
                QueueGroup::Unassigned => true,
            }
    }
}

#[cfg(test)]
#[path = "queue_watch_test.rs"]
mod queue_watch_test;
