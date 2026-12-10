//! A registration is woken when a call is queued for it, instead of at its next poll.

use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_backend::types::{Channel, Event, EventStream, QueueGroup};
use ostrel_proto::identifiers::{GroupName, OpId, RegId};

use super::queue_wakes::{Enrollment, QueueWakes};
use crate::subscriptions::Subscriptions;

/// The answer to a subscription the Session asked for again: the stream, or why the Backend gave none.
pub type Reopened = Result<EventStream, String>;

/// The notifications of the queues one registration claims from: its group's queue and the unassigned queue of
/// each of its ops. A hint only: a Backend that publishes none, a subscription it refuses or ends, and a
/// notification that is lost leave the registration to the poll, which is what makes it converge. A
/// registration whose subscription is closed, as every one is until its first, is subscribed beside the frames of
/// its responder: as soon as the registration is answered, and again at each claim tick until it is open.
pub struct QueueWatch {
    reg_id: RegId,
    group: GroupName,
    ops: Vec<OpId>,
    /// What to subscribe to again; empty where the Backend publishes nothing, which is never retried.
    channels: Vec<Channel>,
    events: Option<EventStream>,
    /// Whether a subscription was asked for and its answer has not come back.
    reopening: bool,
    /// Whether the registration was said to poll, so that one outage is one warning.
    said_it_polls: bool,
    /// The registration's place among the wakes of its node, which gives it its notifications: none for a
    /// watch a test feeds by hand.
    enrollment: Option<Enrollment>,
}

impl fmt::Debug for QueueWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueueWatch")
            .field("reg_id", &self.reg_id)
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

    /// The watch of the queues of `ops` for `group`, which holds no subscription yet: nothing waits for the
    /// Backend here. [`Self::reopen_request`] asks for the subscription, and the claim the Session makes when
    /// it opens picks up a call queued before it did, so none is lost to the window between the registration
    /// reaching the Backend and the subscription. Where the Backend publishes nothing there is nothing to
    /// subscribe to and the registration polls.
    #[must_use]
    pub fn of_registration(
        subscriptions: &Subscriptions,
        reg_id: RegId,
        group: &GroupName,
        ops: &[OpId],
    ) -> Self {
        let channels = ops
            .iter()
            .flat_map(|op| subscriptions.of_registration(op, group))
            .collect();
        Self::closed(reg_id, group.clone(), ops.to_vec(), channels)
    }

    /// Enrolls the registration among the wakes of its node, once the Backend holds it: a registration the
    /// Backend refused never touches the enrollment of the one that holds the same `reg_id`.
    pub fn enroll_in(&mut self, wakes: &Arc<QueueWakes>) {
        self.enrollment = Some(wakes.enroll(self.reg_id, &self.group, &self.ops));
    }

    /// The enrollment of the registration among the wakes of its node, where it has one.
    #[must_use]
    pub fn enrollment(&self) -> Option<&Enrollment> {
        self.enrollment.as_ref()
    }

    /// A watch of `channels` that holds no subscription yet, which [`Self::reopen_request`] asks for. Public only
    /// so that the tests of the edge crate can build one.
    #[doc(hidden)]
    #[must_use]
    pub fn closed(reg_id: RegId, group: GroupName, ops: Vec<OpId>, channels: Vec<Channel>) -> Self {
        Self {
            reg_id,
            group,
            ops,
            channels,
            events: None,
            reopening: false,
            said_it_polls: false,
            enrollment: None,
        }
    }

    /// Subscribes to `channels` for at most [`Self::OPEN_BOUND`].
    pub async fn subscribe(backend: &dyn Backend, channels: &[Channel]) -> Reopened {
        match tokio::time::timeout(Self::OPEN_BOUND, backend.subscribe(channels)).await {
            Ok(Ok(events)) => Ok(events),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_elapsed) => Err("the Backend did not subscribe it in time".to_owned()),
        }
    }

    /// The channels to subscribe to again, once, when the subscription is closed and none is being asked for;
    /// none where it is open, where the Backend publishes nothing, and while an answer is awaited.
    pub fn reopen_request(&mut self) -> Option<Vec<Channel>> {
        if self.events.is_some() || self.channels.is_empty() || self.reopening {
            return None;
        }
        self.reopening = true;
        Some(self.channels.clone())
    }

    /// Takes what a subscription asked for came back with: the stream, which the watch reads from now on, or
    /// the reason it did not come, after which the registration polls.
    pub fn reopened(&mut self, outcome: Reopened) {
        self.reopening = false;
        match outcome {
            Ok(events) => {
                self.events = Some(events);
                tracing::debug!(reg_id = %self.reg_id, group = %self.group, "a registration's queue watch is open");
                if std::mem::take(&mut self.said_it_polls) {
                    tracing::info!(reg_id = %self.reg_id, group = %self.group, "a registration's queue watch is open again; its calls wake it");
                }
            }
            Err(why) => self.polls(&why),
        }
    }

    /// Whether the watch holds a subscription.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.events.is_some()
    }

    fn polls(&mut self, why: &str) {
        if !std::mem::replace(&mut self.said_it_polls, true) {
            tracing::warn!(reg_id = %self.reg_id, group = %self.group, %why, "a registration's queue watch is closed; it claims at its poll interval until it is open again");
        }
    }

    /// A watch fed by `events`, of which it reads the ones that queue a call for `group` or for no group yet
    /// among `ops`. Public only so that the tests of the edge crate can build one.
    #[doc(hidden)]
    pub fn from_events(
        reg_id: RegId,
        group: GroupName,
        ops: Vec<OpId>,
        events: EventStream,
    ) -> Self {
        Self {
            reg_id,
            group,
            ops,
            channels: Vec::new(),
            events: Some(events),
            reopening: false,
            said_it_polls: false,
            enrollment: None,
        }
    }

    /// Ready once a call was queued for the registration, having read the notifications that wait, so that a
    /// burst of calls wakes it once and one claim takes them all, up to [`Self::READ_PER_POLL`] notifications: a
    /// larger burst makes more wakes. Pending while nothing was and once the subscription has ended.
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
