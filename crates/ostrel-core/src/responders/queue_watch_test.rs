use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use futures_util::task::noop_waker_ref;
use ostrel_backend::types::{Event, EventStream, QueueGroup};
use ostrel_proto::identifiers::{GroupName, OpId};

use super::QueueWatch;
use crate::test_support::Watchdog;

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

/// A stream that always has `event` ready, and counts how many it gave.
struct Endless {
    event: Event,
    given: Arc<AtomicUsize>,
}

impl futures_core::Stream for Endless {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<Event>> {
        let _before = self.given.fetch_add(1, Ordering::SeqCst);
        Poll::Ready(Some(self.event.clone()))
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

fn endless(event: Event) -> (EventStream, Counters) {
    let counters = Counters {
        polled: Arc::new(AtomicUsize::new(0)),
        given: Arc::new(AtomicUsize::new(0)),
    };
    let stream = Endless {
        event,
        given: Arc::clone(&counters.given),
    };
    (Box::pin(stream), counters)
}

struct Woken(AtomicUsize);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        let _before = self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn poll(watch: &mut QueueWatch) -> Poll<()> {
    watch.poll_enqueued(&mut Context::from_waker(noop_waker_ref()))
}

fn watch_of(stream: EventStream) -> QueueWatch {
    QueueWatch::from_events(
        "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01"
            .parse()
            .expect("the test registration id is valid"),
        group("eu"),
        vec![op(CREATE)],
        stream,
    )
}

#[test]
fn a_call_queued_for_the_op_and_group_of_the_registration_wakes_it() {
    let (stream, read) = scripted(vec![Some(enqueued(CREATE, QueueGroup::Group(group("eu"))))]);
    let mut watch = watch_of(stream);

    let woke = poll(&mut watch);

    assert_eq!((woke, read.given()), (Poll::Ready(()), 1));
}

#[test]
fn a_call_queued_for_no_group_yet_among_the_ops_of_the_registration_wakes_it() {
    let (stream, read) = scripted(vec![Some(enqueued(CREATE, QueueGroup::Unassigned))]);
    let mut watch = watch_of(stream);

    let woke = poll(&mut watch);

    assert_eq!((woke, read.given()), (Poll::Ready(()), 1));
}

#[test]
fn a_call_queued_for_another_op_or_another_group_wakes_nothing_each_alone() {
    let others = [
        (
            "another op, its own group",
            enqueued(LOOKUP, QueueGroup::Group(group("eu"))),
        ),
        (
            "the op, another group",
            enqueued(CREATE, QueueGroup::Group(group("us"))),
        ),
        (
            "another op, no group yet",
            enqueued(LOOKUP, QueueGroup::Unassigned),
        ),
    ];
    for (what, event) in others {
        let (stream, read) = scripted(vec![Some(event), None]);
        let mut watch = watch_of(stream);

        let woke = poll(&mut watch);

        assert_eq!((woke, read.given()), (Poll::Pending, 1), "{what}");
    }
}

#[test]
fn an_event_that_is_no_queue_notification_wakes_nothing() {
    let (stream, read) = scripted(vec![
        Some(Event::MembershipChanged { op: op(CREATE) }),
        None,
    ]);
    let mut watch = watch_of(stream);

    let woke = poll(&mut watch);

    assert_eq!((woke, read.given()), (Poll::Pending, 1));
}

#[test]
fn a_subscription_that_ended_wakes_nothing_more_and_is_not_polled_again() {
    let (stream, read) = scripted(Vec::new());
    let mut watch = watch_of(stream);

    let first = poll(&mut watch);
    let second = poll(&mut watch);

    assert_eq!(
        (first, second, read.polled()),
        (Poll::Pending, Poll::Pending, 1)
    );
}

#[test]
fn a_poll_reads_a_bounded_number_of_notifications_and_asks_to_be_polled_again() {
    let _bounded = Watchdog::watch("a poll over a stream that never runs dry");
    let (stream, read) = endless(enqueued(LOOKUP, QueueGroup::Unassigned));
    let mut watch = watch_of(stream);
    let woken = Arc::new(Woken(AtomicUsize::new(0)));
    let waker = Waker::from(Arc::clone(&woken));

    let polled = watch.poll_enqueued(&mut Context::from_waker(&waker));

    assert_eq!(
        (polled, read.given(), woken.0.load(Ordering::SeqCst)),
        (Poll::Pending, QueueWatch::READ_PER_POLL, 1)
    );
}

#[test]
fn a_poll_over_notifications_that_all_queue_a_call_wakes_after_the_bound() {
    let _bounded = Watchdog::watch("a poll over a stream that always queues a call");
    let (stream, read) = endless(enqueued(CREATE, QueueGroup::Unassigned));
    let mut watch = watch_of(stream);

    let polled = poll(&mut watch);

    assert_eq!(
        (polled, read.given()),
        (Poll::Ready(()), QueueWatch::READ_PER_POLL)
    );
}

#[test]
fn a_burst_of_calls_queued_between_two_reads_wakes_the_registration_once() {
    let (stream, _read) = scripted(vec![
        Some(enqueued(LOOKUP, QueueGroup::Group(group("eu")))),
        Some(enqueued(CREATE, QueueGroup::Group(group("us")))),
        None,
        Some(enqueued(CREATE, QueueGroup::Group(group("eu")))),
        Some(enqueued(CREATE, QueueGroup::Unassigned)),
        Some(enqueued(CREATE, QueueGroup::Group(group("eu")))),
        None,
    ]);
    let mut watch = watch_of(stream);

    let before_any_matches = poll(&mut watch);
    let burst = poll(&mut watch);
    let after_the_burst = poll(&mut watch);

    assert_eq!(
        (before_any_matches, burst, after_the_burst),
        (Poll::Pending, Poll::Ready(()), Poll::Pending)
    );
}
