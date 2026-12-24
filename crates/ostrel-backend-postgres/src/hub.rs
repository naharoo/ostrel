use std::collections::{BTreeSet, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Waker};

use futures_core::Stream;
use ostrel_backend::types::{Channel, Delivery, Event, EventStream, INBOX_CAPACITY};
use ostrel_backend::{BackendError, Result};

use crate::notices::{Notice, decode};

/// The open subscriptions of a node, and whether the listen connections that feed them are all up. A subscription
/// closes when its stream is dropped.
///
/// Delivery is interrupted from the moment a listen connection is lost until every connection that was lost is
/// back, and a subscription is told so once at each end: the Postgres channel that carries an Ostrel channel is
/// the hash of its name taken inside the server, so the node cannot tell which connection an Ostrel channel
/// depends on, and every subscription is told.
#[derive(Debug, Default)]
pub(crate) struct Hub {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    subscriptions: Vec<Weak<Subscription>>,
    /// The listen connections that are down.
    down: BTreeSet<usize>,
}

impl Hub {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The state is a list of weak references and a set of numbers, which a panic cannot leave inconsistent, so a
    /// poisoned one is used as it is.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A stream of the events published on `channels` from now on; one that starts `Interrupted` while delivery
    /// is.
    pub(crate) fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        if channels.is_empty() {
            return Err(BackendError::Invalid {
                detail: "a subscription needs at least one channel".to_owned(),
            });
        }
        let subscription = Arc::new(Subscription {
            channels: Mutex::new(channels.iter().map(Channel::name).collect()),
            inbox: Mutex::new(Inbox::default()),
        });
        let mut state = self.state();
        if !state.down.is_empty() {
            subscription.deliver(&Event::Delivery(Delivery::Interrupted));
        }
        state.subscriptions.push(Arc::downgrade(&subscription));
        Ok(Box::pin(Subscriber(subscription)))
    }

    /// Stops delivering `channels` to every open subscription, which keep their other channels and the events
    /// already delivered.
    pub(crate) fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        if channels.is_empty() {
            return Err(BackendError::Invalid {
                detail: "an unsubscribe needs at least one channel".to_owned(),
            });
        }
        let names: Vec<String> = channels.iter().map(Channel::name).collect();
        for subscription in self.open() {
            subscription
                .channels()
                .retain(|channel| !names.contains(channel));
        }
        Ok(())
    }

    /// Delivers a notice to the subscriptions of its channel. One that is not readable carries nothing a
    /// subscription could use and is dropped.
    pub(crate) fn receive(&self, notice: &str) {
        match decode(notice) {
            Ok(Notice { channel, event }) => {
                for subscription in self.open() {
                    if subscription.holds(&channel) {
                        subscription.deliver(&event);
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "dropped a notice the Postgres backend cannot read");
            }
        }
    }

    /// The listen connection `index` is down: while it is, notifications published may not arrive.
    pub(crate) fn connection_lost(&self, index: usize) {
        let mut state = self.state();
        let first = state.down.is_empty();
        state.down.insert(index);
        if first {
            tell(&open_of(&mut state), Delivery::Interrupted);
        }
    }

    /// The listen connection `index` listens again. Once none is down, some of what was published since the
    /// first was lost may be missing, and the subscriptions are told to read what they wait on again.
    pub(crate) fn connection_restored(&self, index: usize) {
        let mut state = self.state();
        if state.down.remove(&index) && state.down.is_empty() {
            tell(&open_of(&mut state), Delivery::Resumed);
        }
    }

    /// Whether the listen connection `index` is down.
    pub(crate) fn is_down(&self, index: usize) -> bool {
        self.state().down.contains(&index)
    }

    /// The subscriptions whose stream is still held; the others are forgotten.
    fn open(&self) -> Vec<Arc<Subscription>> {
        open_of(&mut self.state())
    }
}

fn open_of(state: &mut State) -> Vec<Arc<Subscription>> {
    state
        .subscriptions
        .retain(|subscription| subscription.strong_count() > 0);
    state
        .subscriptions
        .iter()
        .filter_map(Weak::upgrade)
        .collect()
}

fn tell(subscriptions: &[Arc<Subscription>], notice: Delivery) {
    for subscription in subscriptions {
        subscription.deliver(&Event::Delivery(notice));
    }
}

#[derive(Debug)]
struct Subscription {
    /// By the names the notices carry.
    channels: Mutex<Vec<String>>,
    inbox: Mutex<Inbox>,
}

#[derive(Debug, Default)]
struct Inbox {
    events: VecDeque<Event>,
    waker: Option<Waker>,
    /// Set when the inbox dropped its oldest event, and cleared once the holder was told.
    overflowed: bool,
}

impl Subscription {
    /// A channel list is only ever filtered, which a panic cannot leave inconsistent, so a poisoned one is used as
    /// it is.
    fn channels(&self) -> MutexGuard<'_, Vec<String>> {
        self.channels.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn holds(&self, channel: &str) -> bool {
        self.channels().iter().any(|name| name == channel)
    }

    /// An inbox holds only events and a waker, which a panic cannot leave inconsistent, so a poisoned inbox is
    /// used as it is.
    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deliver(&self, event: &Event) {
        let mut inbox = self.inbox();
        if inbox.events.len() == INBOX_CAPACITY {
            inbox.events.pop_front();
            inbox.overflowed = true;
        }
        inbox.events.push_back(event.clone());
        if let Some(waker) = inbox.waker.take() {
            waker.wake();
        }
    }
}

/// The stream of a subscription: dropping it closes the subscription.
struct Subscriber(Arc<Subscription>);

impl Stream for Subscriber {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let mut inbox = self.0.inbox();
        if let Some(event) = inbox.events.pop_front() {
            return Poll::Ready(Some(event));
        }
        if std::mem::take(&mut inbox.overflowed) {
            return Poll::Ready(Some(Event::Delivery(Delivery::Resumed)));
        }
        inbox.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
#[path = "hub_test.rs"]
mod hub_test;
