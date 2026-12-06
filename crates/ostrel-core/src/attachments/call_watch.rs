//! A party waiting on a call is woken when the call changes, instead of at its next poll.

use futures_core::Stream as _;
use ostrel_backend::Backend;
use ostrel_backend::types::{Channel, Event, EventStream};
use ostrel_proto::identifiers::CallId;

/// The notifications of one call's channel for as long as a party waits on it. A hint only: a Backend that
/// publishes none, a subscription it refuses or ends, and an event that never arrives leave the party to its
/// poll, which is what makes it converge.
pub struct CallWatch {
    call_id: CallId,
    events: Option<EventStream>,
}

impl CallWatch {
    /// Subscribes to the call's channel. Open it before the first read of the call, so a change between the
    /// read and the subscription cannot be missed.
    pub async fn open(backend: &dyn Backend, call_id: CallId) -> Self {
        let events = backend
            .subscribe(&[Channel::Call(call_id)])
            .await
            .inspect_err(|error| {
                tracing::debug!(%error, %call_id, "no notifications for a call a party waits on; it polls");
            })
            .ok();
        Self { call_id, events }
    }

    /// Resolves each time the call changed, and stays pending while nothing did or once the subscription
    /// has ended.
    pub async fn changed(&mut self) {
        loop {
            let Some(events) = self.events.as_mut() else {
                return std::future::pending().await;
            };
            match std::future::poll_fn(|context| events.as_mut().poll_next(context)).await {
                Some(Event::CallChanged { call_id, .. }) if call_id == self.call_id => return,
                Some(_) => {}
                None => self.events = None,
            }
        }
    }
}

#[cfg(test)]
#[path = "call_watch_test.rs"]
mod call_watch_test;
