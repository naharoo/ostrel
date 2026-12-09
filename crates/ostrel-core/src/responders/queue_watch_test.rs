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
