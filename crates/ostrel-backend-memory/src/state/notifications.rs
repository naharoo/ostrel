use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Waker};

use futures_core::Stream;
use ostrel_backend::BackendError;
use ostrel_backend::types::{Channel, Event, EventStream};

/// How many undelivered notifications a subscription holds before it drops the oldest. Notifications are hints,
/// so a subscriber that falls behind loses some and converges by polling.
const INBOX_CAPACITY: usize = 1024;

/// The open subscriptions. A subscription closes when its stream is dropped.
#[derive(Debug, Default)]
pub(crate) struct NotificationsState {
    subscriptions: Vec<Weak<Subscription>>,
}

#[derive(Debug)]
struct Subscription {
    channels: Vec<Channel>,
    inbox: Mutex<Inbox>,
}

#[derive(Debug, Default)]
struct Inbox {
    events: VecDeque<Event>,
    waker: Option<Waker>,
}

impl Subscription {
    /// An inbox holds only events and a waker, which a panic cannot leave inconsistent, so a poisoned inbox is
    /// used as it is.
    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deliver(&self, event: &Event) {
        let mut inbox = self.inbox();
        if inbox.events.len() == INBOX_CAPACITY {
            inbox.events.pop_front();
        }
        inbox.events.push_back(event.clone());
        if let Some(waker) = inbox.waker.take() {
            waker.wake();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NotificationsError {
    #[error("a subscription needs at least one channel")]
    NoChannels,
}

impl From<NotificationsError> for BackendError {
    fn from(error: NotificationsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

impl NotificationsState {
    /// A stream of the events published on `channels` from now on.
    pub(crate) fn subscribe(
        &mut self,
        channels: &[Channel],
    ) -> Result<EventStream, NotificationsError> {
        if channels.is_empty() {
            return Err(NotificationsError::NoChannels);
        }
        let subscription = Arc::new(Subscription {
            channels: channels.to_vec(),
            inbox: Mutex::new(Inbox::default()),
        });
        self.subscriptions.push(Arc::downgrade(&subscription));
        Ok(Box::pin(Subscriber(subscription)))
    }

    pub(crate) fn publish(&mut self, channel: &Channel, event: &Event) {
        self.subscriptions.retain(|subscription| {
            let Some(subscription) = subscription.upgrade() else {
                return false;
            };
            if subscription.channels.contains(channel) {
                subscription.deliver(event);
            }
            true
        });
    }
}

struct Subscriber(Arc<Subscription>);

impl Stream for Subscriber {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let mut inbox = self.0.inbox();
        if let Some(event) = inbox.events.pop_front() {
            return Poll::Ready(Some(event));
        }
        inbox.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
#[path = "notifications_test.rs"]
mod notifications_test;
