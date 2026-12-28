use std::pin::Pin;
use std::task::{Context, Poll};

use futures_core::Stream;

use crate::types::{Event, EventStream};

/// The events of every shard's stream in turn. It ends as soon as one stream does: a shard whose stream ended may
/// have missed events, and the subscriber that sees the end subscribes again.
pub(crate) struct MergedEvents {
    streams: Vec<EventStream>,
    turn: usize,
}

impl MergedEvents {
    pub(crate) fn new(streams: Vec<EventStream>) -> Self {
        Self { streams, turn: 0 }
    }
}

impl Stream for MergedEvents {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let this = self.get_mut();
        let mut asked = 0;
        while asked < this.streams.len() {
            let index = this.turn % this.streams.len();
            let Some(stream) = this.streams.get_mut(index) else {
                break;
            };
            match stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(event)) => {
                    this.turn = index + 1;
                    return Poll::Ready(Some(event));
                }
                Poll::Ready(None) => {
                    this.streams.clear();
                    return Poll::Ready(None);
                }
                Poll::Pending => {
                    this.turn = index + 1;
                    asked += 1;
                }
            }
        }
        if this.streams.is_empty() {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }
}

#[cfg(test)]
#[path = "events_test.rs"]
mod events_test;
