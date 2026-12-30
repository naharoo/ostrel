use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use super::notifications::{Delivery, Event, INBOX_CAPACITY};

/// What one subscription holds of the notifications published to it: a bounded queue that drops its oldest event
/// past [`INBOX_CAPACITY`] and ends what it kept with [`Delivery::Resumed`], so the holder reads what it waits on
/// again. Every adapter's subscription is one, so the rule is written once.
#[derive(Debug, Default)]
pub struct Inbox {
    state: Mutex<InboxState>,
}

#[derive(Debug, Default)]
struct InboxState {
    events: VecDeque<Event>,
    waker: Option<Waker>,
    /// Set when the inbox dropped its oldest event, and cleared once the holder was told.
    overflowed: bool,
}

impl Inbox {
    /// A state holds only events and a waker, which a panic cannot leave inconsistent, so a poisoned one is used as
    /// it is.
    fn state(&self) -> MutexGuard<'_, InboxState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds `event`, dropping the oldest event first when the inbox is full, and wakes the poll that waits.
    pub fn deliver(&self, event: &Event) {
        let mut state = self.state();
        if state.events.len() == INBOX_CAPACITY {
            state.events.pop_front();
            state.overflowed = true;
        }
        state.events.push_back(event.clone());
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }

    /// The oldest event held, else [`Delivery::Resumed`] once for a drop, else pending until a delivery wakes `cx`.
    pub fn poll_next(&self, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let mut state = self.state();
        if let Some(event) = state.events.pop_front() {
            return Poll::Ready(Some(event));
        }
        if std::mem::take(&mut state.overflowed) {
            return Poll::Ready(Some(Event::Delivery(Delivery::Resumed)));
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }

    /// The events held, oldest first, without taking them.
    #[doc(hidden)]
    pub fn queued(&self) -> Vec<Event> {
        self.state().events.iter().cloned().collect()
    }
}

#[cfg(test)]
#[path = "inbox_test.rs"]
mod inbox_test;
