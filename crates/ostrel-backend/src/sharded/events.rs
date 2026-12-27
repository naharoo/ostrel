use std::pin::Pin;
use std::task::{Context, Poll};

use futures_core::Stream;

use crate::types::{Event, EventStream};

pub(crate) struct MergedEvents {
    streams: Vec<EventStream>,
}

impl MergedEvents {
    pub(crate) fn new(streams: Vec<EventStream>) -> Self {
        Self { streams }
    }
}

impl Stream for MergedEvents {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let _ = (self, cx);
        unimplemented!()
    }
}

#[cfg(test)]
#[path = "events_test.rs"]
mod events_test;
