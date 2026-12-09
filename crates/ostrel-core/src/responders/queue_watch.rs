//! A registration is woken when a call is queued for it, instead of at its next poll.

use std::fmt;
use std::task::{Context, Poll};
use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_backend::types::{Channel, Event, EventStream, QueueGroup};
use ostrel_proto::identifiers::{GroupName, OpId};

use crate::subscriptions::Subscriptions;

/// The notifications of the queues one registration claims from: its group's queue and the unassigned queue of
/// each of its ops. A hint only: a Backend that publishes none, a subscription it refuses or ends, and a
/// notification that is lost leave the registration to the poll, which is what makes it converge. A
/// registration whose subscription is closed is subscribed again at its next claim, until it is open.
pub struct QueueWatch {
    group: GroupName,
    ops: Vec<OpId>,
    /// What to subscribe to again; empty where the Backend publishes nothing, which is never retried.
    channels: Vec<Channel>,
    events: Option<EventStream>,
    /// Whether the registration was said to poll, so that one outage is one warning.
    said_it_polls: bool,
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

    /// The watch of the queues of `ops` for `group`, subscribed for at most [`Self::OPEN_BOUND`]. Where the
    /// Backend publishes nothing it never has a subscription; where it does not subscribe the registration in
    /// time, or refuses, the registration polls, says so once, and is subscribed again by [`Self::reopen`].
    /// Open it before the registration reaches the Backend, so a call queued right after cannot be missed.
    pub async fn open(
        backend: &dyn Backend,
        subscriptions: &Subscriptions,
        group: &GroupName,
        ops: &[OpId],
    ) -> Self {
        let channels: Vec<_> = ops
            .iter()
            .flat_map(|op| subscriptions.of_registration(op, group))
            .collect();
        let mut watch = Self {
            group: group.clone(),
            ops: ops.to_vec(),
            channels,
            events: None,
            said_it_polls: false,
        };
        watch.reopen(backend).await;
        watch
    }

    /// Subscribes again if the subscription is closed, for at most [`Self::OPEN_BOUND`], and does nothing if it
    /// is open or the Backend publishes nothing.
    pub async fn reopen(&mut self, backend: &dyn Backend) {
        if self.events.is_some() || self.channels.is_empty() {
            return;
        }
        match tokio::time::timeout(Self::OPEN_BOUND, backend.subscribe(&self.channels)).await {
            Ok(Ok(events)) => {
                self.events = Some(events);
                tracing::debug!(group = %self.group, "a registration's queue watch is open");
                if std::mem::take(&mut self.said_it_polls) {
                    tracing::info!(group = %self.group, "a registration's queue watch is open again; its calls wake it");
                }
            }
            Ok(Err(error)) => self.polls(&error.to_string()),
            Err(_elapsed) => self.polls("the Backend did not subscribe it in time"),
        }
    }

    fn polls(&mut self, why: &str) {
        if !std::mem::replace(&mut self.said_it_polls, true) {
            tracing::warn!(group = %self.group, %why, "a registration's queue watch is closed; it claims at its poll interval until it is open again");
        }
    }

    /// A watch fed by `events`, of which it reads the ones that queue a call for `group` or for no group yet
    /// among `ops`.
    pub fn from_events(group: GroupName, ops: Vec<OpId>, events: EventStream) -> Self {
        Self {
            group,
            ops,
            channels: Vec::new(),
            events: Some(events),
            said_it_polls: false,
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
                Poll::Ready(None) => {
                    self.events = None;
                    self.polls("the subscription ended");
                }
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
