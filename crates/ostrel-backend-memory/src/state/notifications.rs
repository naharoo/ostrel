use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll};

use futures_core::Stream;
use ostrel_backend::BackendError;
use ostrel_backend::types::{Channel, Event, EventStream, Inbox};

/// The open subscriptions. A subscription closes when its stream is dropped.
#[derive(Debug, Default)]
pub(crate) struct NotificationsState {
    subscriptions: Vec<Weak<Subscription>>,
}

#[derive(Debug)]
struct Subscription {
    channels: Mutex<Vec<Channel>>,
    inbox: Inbox,
}

impl Subscription {
    /// A channel list is only ever filtered, which a panic cannot leave inconsistent, so a poisoned one is used as
    /// it is.
    fn channels(&self) -> MutexGuard<'_, Vec<Channel>> {
        self.channels.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NotificationsError {
    #[error("a subscription needs at least one channel")]
    NoChannels,
    #[error("an unsubscribe needs at least one channel")]
    NothingToUnsubscribe,
    #[error("channel {channel} does not carry {event:?}")]
    NotCarried { channel: Channel, event: Box<Event> },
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
            channels: Mutex::new(channels.to_vec()),
            inbox: Inbox::default(),
        });
        self.subscriptions.push(Arc::downgrade(&subscription));
        Ok(Box::pin(Subscriber(subscription)))
    }

    /// Stops delivering `channels` to every open subscription, which keep their other channels and the events
    /// already delivered.
    pub(crate) fn unsubscribe(&mut self, channels: &[Channel]) -> Result<(), NotificationsError> {
        if channels.is_empty() {
            return Err(NotificationsError::NothingToUnsubscribe);
        }
        for subscription in self.open() {
            subscription
                .channels()
                .retain(|channel| !channels.contains(channel));
        }
        Ok(())
    }

    /// Publishes an event a node sends, which must be one its channel carries.
    pub(crate) fn notify(
        &mut self,
        channel: &Channel,
        event: &Event,
    ) -> Result<(), NotificationsError> {
        if !channel.carries(event) {
            return Err(NotificationsError::NotCarried {
                channel: channel.clone(),
                event: Box::new(event.clone()),
            });
        }
        self.publish(channel, event);
        Ok(())
    }

    pub(crate) fn publish(&mut self, channel: &Channel, event: &Event) {
        for subscription in self.open() {
            if subscription.channels().contains(channel) {
                subscription.inbox.deliver(event);
            }
        }
    }

    /// The subscriptions whose stream is still held; the others are forgotten.
    fn open(&mut self) -> Vec<Arc<Subscription>> {
        let open: Vec<Arc<Subscription>> = self
            .subscriptions
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        self.subscriptions
            .retain(|subscription| subscription.strong_count() > 0);
        open
    }
}

struct Subscriber(Arc<Subscription>);

impl Stream for Subscriber {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        self.0.inbox.poll_next(cx)
    }
}

#[cfg(test)]
#[path = "notifications_test.rs"]
mod notifications_test;
