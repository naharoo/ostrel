use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_util::task::noop_waker_ref;
use ostrel_backend::types::{Event, EventStream, QueueGroup};
use ostrel_proto::identifiers::{GroupName, OpId};

use super::QueueWatch;

const CREATE: &str = "acme.orders.v1.Orders/Create";
const LOOKUP: &str = "acme.orders.v1.Orders/Lookup";

fn group(name: &str) -> GroupName {
    name.parse().expect("the test group name is valid")
}

fn op(name: &str) -> OpId {
    name.parse().expect("the test op is valid")
}

fn enqueued(operation: &str, queue: QueueGroup) -> Event {
    Event::Enqueued {
        op: op(operation),
        group: queue,
    }
}

fn events(events: Vec<Event>) -> EventStream {
    Box::pin(futures_util::stream::iter(events))
}

/// Events with gaps between them: `None` is a moment when the stream has nothing more yet, and the stream
/// ends once the script does.
struct Scripted(VecDeque<Option<Event>>);

impl futures_core::Stream for Scripted {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<Event>> {
        match self.0.pop_front() {
            Some(Some(event)) => Poll::Ready(Some(event)),
            Some(None) => Poll::Pending,
            None => Poll::Ready(None),
        }
    }
}

fn scripted(items: Vec<Option<Event>>) -> EventStream {
    Box::pin(Scripted(items.into()))
}

fn poll(watch: &mut QueueWatch) -> Poll<()> {
    watch.poll_enqueued(&mut Context::from_waker(noop_waker_ref()))
}

#[test]
fn only_a_call_queued_for_an_op_and_group_of_the_registration_wakes_it() {
    let mut watch = QueueWatch::from_events(
        group("eu"),
        vec![op(CREATE)],
        events(vec![
            enqueued(LOOKUP, QueueGroup::Group(group("eu"))),
            enqueued(CREATE, QueueGroup::Group(group("us"))),
            enqueued(CREATE, QueueGroup::Group(group("eu"))),
            enqueued(LOOKUP, QueueGroup::Unassigned),
            enqueued(CREATE, QueueGroup::Unassigned),
        ]),
    );

    let first = poll(&mut watch);
    let second = poll(&mut watch);
    let third = poll(&mut watch);

    assert_eq!(
        (first, second, third),
        (Poll::Ready(()), Poll::Ready(()), Poll::Pending)
    );
}

#[test]
fn an_event_that_is_no_queue_notification_wakes_nothing() {
    let mut watch = QueueWatch::from_events(
        group("eu"),
        vec![op(CREATE)],
        events(vec![Event::MembershipChanged { op: op(CREATE) }]),
    );

    assert_eq!(poll(&mut watch), Poll::Pending);
}

#[test]
fn a_subscription_that_ended_wakes_nothing_more_and_is_not_polled_again() {
    let mut watch = QueueWatch::from_events(group("eu"), vec![op(CREATE)], events(Vec::new()));

    let first = poll(&mut watch);
    let second = poll(&mut watch);

    assert_eq!((first, second), (Poll::Pending, Poll::Pending));
}

#[test]
fn a_burst_of_calls_queued_between_two_reads_wakes_the_registration_once() {
    let mut watch = QueueWatch::from_events(
        group("eu"),
        vec![op(CREATE)],
        scripted(vec![
            Some(enqueued(LOOKUP, QueueGroup::Group(group("eu")))),
            Some(enqueued(CREATE, QueueGroup::Group(group("us")))),
            None,
            Some(enqueued(CREATE, QueueGroup::Group(group("eu")))),
            Some(enqueued(CREATE, QueueGroup::Unassigned)),
            Some(enqueued(CREATE, QueueGroup::Group(group("eu")))),
            None,
        ]),
    );

    let before_any_matches = poll(&mut watch);
    let burst = poll(&mut watch);
    let after_the_burst = poll(&mut watch);

    assert_eq!(
        (before_any_matches, burst, after_the_burst),
        (Poll::Pending, Poll::Ready(()), Poll::Pending)
    );
}
