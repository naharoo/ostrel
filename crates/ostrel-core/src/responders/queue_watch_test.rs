use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

use futures_util::task::noop_waker_ref;
use ostrel_backend::types::{Event, EventStream, QueueGroup};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};

use super::QueueWatch;
use crate::responders::HandFedWakes;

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

const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";

fn reg_id() -> RegId {
    REG.parse().expect("the test registration id is valid")
}

/// Events with gaps between them: `None` is a moment when the stream has nothing more yet, and the stream ends
/// once the script does. It counts what it was asked and what it gave, so a test can say a stream was read.
struct Scripted {
    script: VecDeque<Option<Event>>,
    polled: Arc<AtomicUsize>,
    given: Arc<AtomicUsize>,
}

impl futures_core::Stream for Scripted {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<Event>> {
        let _before = self.polled.fetch_add(1, Ordering::SeqCst);
        match self.script.pop_front() {
            Some(Some(event)) => {
                let _before = self.given.fetch_add(1, Ordering::SeqCst);
                Poll::Ready(Some(event))
            }
            Some(None) => Poll::Pending,
            None => Poll::Ready(None),
        }
    }
}

struct Counters {
    polled: Arc<AtomicUsize>,
    given: Arc<AtomicUsize>,
}

impl Counters {
    fn polled(&self) -> usize {
        self.polled.load(Ordering::SeqCst)
    }

    fn given(&self) -> usize {
        self.given.load(Ordering::SeqCst)
    }
}

fn scripted(items: Vec<Option<Event>>) -> (EventStream, Counters) {
    let counters = Counters {
        polled: Arc::new(AtomicUsize::new(0)),
        given: Arc::new(AtomicUsize::new(0)),
    };
    let stream = Scripted {
        script: items.into(),
        polled: Arc::clone(&counters.polled),
        given: Arc::clone(&counters.given),
    };
    (Box::pin(stream), counters)
}

fn poll(watch: &mut QueueWatch) -> Poll<()> {
    watch.poll_enqueued(&mut Context::from_waker(noop_waker_ref()))
}

/// A watch of the registration of `eu` for `CREATE`, enrolled among the wakes it is built through, whose
/// subscription the test closed over `stream`.
fn watch_over(stream: EventStream) -> QueueWatch {
    let hub = HandFedWakes::new();
    let mut watch = hub.watch(reg_id(), &group("eu"), &[op(CREATE)]);
    watch.enroll_in(hub.wakes());
    watch.reopened(Ok(stream));
    watch
}

/// A watch that reads the feed the node gives it, and the hub that wakes it.
fn watch_on_the_feed() -> (QueueWatch, HandFedWakes) {
    let hub = HandFedWakes::new();
    let mut watch = hub.watch(reg_id(), &group("eu"), &[op(CREATE)]);
    watch.enroll_in(hub.wakes());
    let enrollment = watch.enrollment().expect("the watch is enrolled");
    enrollment.credited(true);
    let feed = hub.feed(enrollment.feed_ticket());
    watch.reopened(feed);
    (watch, hub)
}

#[test]
fn a_call_queued_for_the_op_and_group_of_the_registration_wakes_it_once() {
    let (mut watch, hub) = watch_on_the_feed();

    let before = poll(&mut watch);
    hub.enqueue(&op(CREATE), &group("eu"));
    let woken = poll(&mut watch);
    let after = poll(&mut watch);

    assert_eq!(
        (before, woken, after),
        (Poll::Pending, Poll::Ready(()), Poll::Pending)
    );
}

#[test]
fn a_call_queued_for_another_op_or_another_group_wakes_nothing_each_alone() {
    let others = [
        ("another op, its own group", op(LOOKUP), group("eu")),
        ("the op, another group", op(CREATE), group("us")),
    ];
    for (what, other_op, other_group) in others {
        let (mut watch, hub) = watch_on_the_feed();

        hub.enqueue(&other_op, &other_group);

        assert_eq!(poll(&mut watch), Poll::Pending, "{what}");
    }
}

#[test]
fn a_poll_reads_the_one_notification_that_woke_the_registration_and_no_more() {
    let (stream, read) = scripted(vec![
        Some(enqueued(CREATE, QueueGroup::Group(group("eu")))),
        Some(enqueued(CREATE, QueueGroup::Group(group("eu")))),
        None,
    ]);
    let mut watch = watch_over(stream);

    let first = poll(&mut watch);
    let given_after_the_first = read.given();
    let second = poll(&mut watch);

    assert_eq!(
        (first, given_after_the_first, second, read.given()),
        (Poll::Ready(()), 1, Poll::Ready(()), 2)
    );
}

#[test]
fn a_subscription_that_ended_wakes_nothing_more_and_is_not_polled_again() {
    let (stream, read) = scripted(Vec::new());
    let mut watch = watch_over(stream);

    let first = poll(&mut watch);
    let second = poll(&mut watch);

    assert_eq!(
        (first, second, read.polled(), watch.is_open()),
        (Poll::Pending, Poll::Pending, 1, false)
    );
}

#[test]
fn a_watch_whose_subscription_ended_asks_for_it_again() {
    let (stream, _read) = scripted(Vec::new());
    let mut watch = watch_over(stream);
    let before = watch.reopen_request();

    let _ended = poll(&mut watch);
    let after = watch.reopen_request();

    assert_eq!(
        (before, after),
        (
            None,
            Some(vec![ostrel_backend::types::Channel::Queue {
                op: op(CREATE),
                group: QueueGroup::Group(group("eu")),
            }])
        )
    );
}
