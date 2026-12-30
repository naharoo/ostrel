use std::collections::VecDeque;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use super::notifications::{Delivery, Event, INBOX_CAPACITY};

#[derive(Debug, Default)]
pub struct Inbox {
    state: Mutex<InboxState>,
}

#[derive(Debug, Default)]
struct InboxState {
    events: VecDeque<Event>,
    waker: Option<Waker>,
    overflowed: bool,
}

impl Inbox {
    pub fn deliver(&self, _event: &Event) {
        unimplemented!("skeleton")
    }

    pub fn poll_next(&self, _cx: &mut Context<'_>) -> Poll<Option<Event>> {
        unimplemented!("skeleton")
    }

    pub fn queued(&self) -> Vec<Event> {
        unimplemented!("skeleton")
    }
}

#[cfg(test)]
#[path = "inbox_test.rs"]
mod inbox_test;
