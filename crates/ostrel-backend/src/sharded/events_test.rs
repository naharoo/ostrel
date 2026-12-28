use std::collections::VecDeque;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll};

use ostrel_gateway_proto::identifiers::OpId;
use tokio::sync::mpsc;

use super::*;
use crate::types::QueueGroup;

fn event(name: &str) -> Event {
    Event::Enqueued {
        op: format!("acme.orders.v1.Orders/{name}")
            .parse::<OpId>()
            .unwrap(),
        group: QueueGroup::Unassigned,
    }
}

struct Ready(VecDeque<Event>);

impl Stream for Ready {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Event>> {
        Poll::Ready(self.0.pop_front())
    }
}

struct Channeled(mpsc::UnboundedReceiver<Event>);

impl Stream for Channeled {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        self.0.poll_recv(cx)
    }
}

fn ready(names: &[&str]) -> EventStream {
    Box::pin(Ready(names.iter().map(|name| event(name)).collect()))
}

async fn next(merged: &mut MergedEvents) -> Option<Event> {
    poll_fn(|cx| Pin::new(&mut *merged).poll_next(cx)).await
}

#[tokio::test]
async fn the_events_of_every_stream_come_out_in_turn_and_each_streams_order_is_kept() {
    let mut merged = MergedEvents::new(vec![ready(&["A1", "A2", "A3"]), ready(&["B1"])]);

    let mut seen = Vec::new();
    while let Some(event) = next(&mut merged).await {
        seen.push(event);
    }

    assert_eq!(
        seen,
        vec![event("A1"), event("B1"), event("A2"), event("A3")]
    );
}

#[tokio::test]
async fn a_stream_that_never_runs_dry_does_not_starve_another() {
    let mut merged = MergedEvents::new(vec![ready(&["A1", "A2", "A3", "A4"]), ready(&["B1"])]);

    let first_two = [next(&mut merged).await, next(&mut merged).await];

    assert_eq!(first_two, [Some(event("A1")), Some(event("B1"))]);
}

#[tokio::test]
async fn the_merged_stream_waits_while_every_stream_waits_and_ends_when_every_stream_has() {
    let (first_sender, first) = mpsc::unbounded_channel();
    let (second_sender, second) = mpsc::unbounded_channel();
    let mut merged = MergedEvents::new(vec![
        Box::pin(Channeled(first)),
        Box::pin(Channeled(second)),
    ]);

    let waiting = poll_fn(|cx| Poll::Ready(Pin::new(&mut merged).poll_next(cx).is_pending())).await;
    second_sender.send(event("B1")).unwrap();
    let delivered = next(&mut merged).await;
    drop(first_sender);
    drop(second_sender);
    let ended = next(&mut merged).await;

    assert!(waiting);
    assert_eq!(delivered, Some(event("B1")));
    assert_eq!(ended, None);
}

#[tokio::test]
async fn a_stream_that_ended_leaves_the_others_running() {
    let (sender, open) = mpsc::unbounded_channel();
    let mut merged = MergedEvents::new(vec![ready(&[]), Box::pin(Channeled(open))]);
    sender.send(event("B1")).unwrap();

    assert_eq!(next(&mut merged).await, Some(event("B1")));
}

#[tokio::test]
async fn no_stream_is_an_ended_stream() {
    let mut merged = MergedEvents::new(Vec::new());

    assert_eq!(next(&mut merged).await, None);
}

#[tokio::test]
async fn the_merged_stream_ends_when_one_stream_has_though_the_others_are_open() {
    let (sender, open) = mpsc::unbounded_channel();
    sender.send(event("B1")).unwrap();
    let mut merged = MergedEvents::new(vec![ready(&[]), Box::pin(Channeled(open))]);

    assert_eq!(next(&mut merged).await, None);
}
