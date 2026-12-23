//! A party waiting on a call is woken when the call changes, instead of at its next poll.

use std::time::Duration;

use ostrel_backend::types::{Channel, Delivery, Event, EventStream};
use ostrel_backend::{Backend, Clock, wait_on};
use ostrel_gateway_proto::identifiers::CallId;

use crate::local_call_wakes::LocalWake;

/// What woke a watch of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Woken {
    /// The call changed.
    Call,
    /// An entry was taken into one of its stream channels, or one of them was granted.
    Stream,
}

/// The notifications of one call's channel for as long as a party waits on it. A hint only: a Backend that
/// publishes none, a subscription it refuses or ends, and an event that never arrives leave the party to its
/// poll, which is what makes it converge.
pub struct CallWatch {
    call_id: CallId,
    events: Option<EventStream>,
    mark: Option<Box<dyn Send>>,
    /// The wake this node gives when it completes the call itself, beside what the Backend announces.
    local: Option<LocalWake>,
    /// Whether the Backend said its delivery is interrupted: what it publishes while so may never arrive. One flag
    /// is the whole state because a watch holds one channel, the call's, so a notice about its delivery is about
    /// all of it; a watch of several channels would need one per channel.
    interrupted: bool,
}

impl CallWatch {
    /// How long a party waits for the Backend to subscribe it, on the node's clock, before it polls instead: a
    /// hint is never worth a stalled call. Real time on a real node; a node whose clock is moved by hand waits
    /// for the Backend until that clock reaches the bound.
    pub const OPEN_BOUND: Duration = Duration::from_millis(250);

    /// Subscribes to the call's channel, for at most [`Self::OPEN_BOUND`] of `clock`. Open it before the first read
    /// of the call, so a change between the read and the subscription cannot be missed.
    /// A Backend that publishes nothing is not asked to subscribe: the party polls at its interval.
    pub async fn open(backend: &dyn Backend, clock: &dyn Clock, call_id: CallId) -> Self {
        if !backend.capabilities().notifications {
            return Self::unwatched(call_id);
        }
        let channels = [Channel::Call(call_id)];
        let subscribed = tokio::select! {
            result = backend.subscribe(&channels) => Some(result),
            () = wait_on(clock, Self::OPEN_BOUND) => None,
        };
        let events = match subscribed {
            Some(Ok(events)) => {
                tracing::debug!(%call_id, "a call watch is open");
                Some(events)
            }
            Some(Err(error)) => {
                tracing::debug!(%error, %call_id, "no notifications for a call a party waits on; it polls");
                None
            }
            None => {
                tracing::debug!(%call_id, "the Backend did not subscribe a party in time; it polls");
                None
            }
        };
        Self {
            call_id,
            events,
            mark: None,
            local: None,
            interrupted: false,
        }
    }

    /// A watch fed by `events`, which carry whatever a node learns of calls.
    pub fn from_events(call_id: CallId, events: EventStream) -> Self {
        Self {
            call_id,
            events: Some(events),
            mark: None,
            local: None,
            interrupted: false,
        }
    }

    /// A watch that never resolves, for a party that is read at its poll interval alone.
    pub fn unwatched(call_id: CallId) -> Self {
        Self {
            call_id,
            events: None,
            mark: None,
            local: None,
            interrupted: false,
        }
    }

    /// This watch, which also resolves when the node itself completes the call.
    #[must_use]
    pub fn with_local(mut self, local: LocalWake) -> Self {
        self.local = Some(local);
        self
    }

    /// Whether the watch holds a subscription that can still announce a change: not one the Backend refused or
    /// did not make in time, and not one that has ended.
    pub fn is_subscribed(&self) -> bool {
        self.events.is_some()
    }

    /// Whether the notifications of the call are known to reach the party: the watch holds a subscription and
    /// the Backend has not said its delivery is interrupted. Only then is the poll a safety net for a lost
    /// notification rather than the party's only way to learn of a change.
    pub fn is_delivering(&self) -> bool {
        self.is_subscribed() && !self.interrupted
    }

    /// This watch, which holds what `mark` makes for exactly as long as it holds a subscription: a watch that has
    /// none never calls `mark`, and one whose subscription ends drops the mark when [`Self::changed`] finds out.
    #[must_use]
    pub fn marked_while_subscribed<M: Send + 'static>(mut self, mark: impl FnOnce() -> M) -> Self {
        self.mark = self
            .is_subscribed()
            .then(|| Box::new(mark()) as Box<dyn Send>);
        self
    }

    /// Resolves each time the call changed or had stream activity, and says which. Pending while nothing did and
    /// once the subscription has ended. A change in whether notifications are delivered resolves it as a change
    /// of the call, since one may be among those lost.
    pub async fn woken(&mut self) -> Woken {
        loop {
            let announced = async {
                let Some(events) = self.events.as_mut() else {
                    return std::future::pending().await;
                };
                std::future::poll_fn(|context| events.as_mut().poll_next(context)).await
            };
            let completed_here = async {
                match &self.local {
                    Some(local) => local.woken().await,
                    None => std::future::pending().await,
                }
            };
            let event = tokio::select! {
                event = announced => event,
                () = completed_here => return Woken::Call,
            };
            match event {
                Some(Event::CallChanged { call_id, .. }) if call_id == self.call_id => {
                    return Woken::Call;
                }
                Some(Event::StreamActivity { stream }) if stream.call_id == self.call_id => {
                    return Woken::Stream;
                }
                Some(Event::Delivery(notice)) => {
                    self.interrupted = notice == Delivery::Interrupted;
                    return Woken::Call;
                }
                Some(_) => {}
                None => {
                    self.events = None;
                    self.mark = None;
                }
            }
        }
    }

    /// Resolves each time the call changed, and stays pending while nothing did or once the subscription
    /// has ended. Stream activity is passed over.
    pub async fn changed(&mut self) {
        while self.woken().await != Woken::Call {}
    }
}

#[cfg(test)]
#[path = "call_watch_test.rs"]
mod call_watch_test;
