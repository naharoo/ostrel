use std::time::Duration;

use ostrel_backend::types::{Channel, Event};
use ostrel_backend::{Clock, ManualClock};
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, NodeId};
use tokio::task::JoinHandle;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{backend_clock, local_clock, logging};

const RETRY_AFTER: Duration = Duration::from_secs(5);
const YIELDS: usize = 1000;

fn attempt(number: u32) -> AttemptRef {
    AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(number).unwrap(),
    }
}

fn cancel(attempt: &AttemptRef, reason: &str) -> Event {
    Event::CancelAttempt {
        attempt: attempt.clone(),
        reason: reason.to_owned(),
    }
}

fn notice(attempt: &AttemptRef, reason: &str) -> StopNotice {
    StopNotice {
        attempt: attempt.clone(),
        reason: reason.to_owned(),
    }
}

struct Listening {
    backend: &'static FakeBackend,
    clock: &'static ManualClock,
    node_id: NodeId,
    notices: StopNotices,
    listener: JoinHandle<()>,
}

impl Listening {
    fn start() -> Self {
        let backend: &'static FakeBackend = Box::leak(Box::new(FakeBackend::new(backend_clock())));
        let clock: &'static ManualClock =
            Box::leak(Box::new(ManualClock::new(local_clock().now())));
        let node_id = NodeId::generate();
        let notices = StopNotices::new();
        let following = notices.clone();
        let listener = tokio::spawn(async move {
            follow_stops(backend, clock, node_id, &following, RETRY_AFTER).await;
        });
        Self {
            backend,
            clock,
            node_id,
            notices,
            listener,
        }
    }

    async fn until_subscribed(&self, subscriptions: usize) {
        for _ in 0..YIELDS {
            if self.backend.open_subscriptions() == subscriptions {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the listener never held {subscriptions} subscriptions");
    }

    async fn until_sleeping(&self, sleepers: usize) {
        for _ in 0..YIELDS {
            if self.clock.sleepers() == sleepers {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the listener never had {sleepers} sleepers on the clock");
    }

    async fn publish(&self, event: Event) {
        self.backend
            .notify(Channel::Node(self.node_id), event)
            .await
            .unwrap();
    }

    fn subscribes(&self) -> Vec<Vec<Channel>> {
        self.backend
            .take_calls()
            .into_iter()
            .filter_map(|call| {
                if let FakeCall::Subscribe(channels) = call {
                    Some(channels)
                } else {
                    None
                }
            })
            .collect()
    }
}

#[tokio::test(start_paused = true)]
async fn a_cancel_of_an_attempt_of_this_node_reaches_every_session_inbox_with_its_reason() {
    let listening = Listening::start();
    let mut first = listening.notices.listen();
    let mut second = listening.notices.listen();
    listening.until_subscribed(1).await;
    let stopped = attempt(1);

    listening.publish(cancel(&stopped, "DEADLINE")).await;

    assert_eq!(first.next().await, Some(notice(&stopped, "DEADLINE")));
    assert_eq!(second.next().await, Some(notice(&stopped, "DEADLINE")));
    assert_eq!(
        listening.subscribes(),
        vec![vec![Channel::Node(listening.node_id)]],
        "the listener holds this node's channel and no other"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancel_published_for_another_node_is_never_delivered() {
    let listening = Listening::start();
    let mut inbox = listening.notices.listen();
    listening.until_subscribed(1).await;
    let other = attempt(1);
    let ours = attempt(2);

    listening
        .backend
        .notify(Channel::Node(NodeId::generate()), cancel(&other, "CANCEL"))
        .await
        .unwrap();
    listening.publish(cancel(&ours, "CANCEL")).await;

    assert_eq!(inbox.next().await, Some(notice(&ours, "CANCEL")));
}

#[tokio::test(start_paused = true)]
async fn cancels_arrive_in_the_order_they_were_published_and_a_duplicate_arrives_twice() {
    let listening = Listening::start();
    let mut inbox = listening.notices.listen();
    listening.until_subscribed(1).await;
    let (first, second) = (attempt(1), attempt(2));

    listening.publish(cancel(&first, "CANCEL")).await;
    listening.publish(cancel(&second, "DEADLINE")).await;
    listening.publish(cancel(&first, "CANCEL")).await;

    assert_eq!(inbox.next().await, Some(notice(&first, "CANCEL")));
    assert_eq!(inbox.next().await, Some(notice(&second, "DEADLINE")));
    assert_eq!(inbox.next().await, Some(notice(&first, "CANCEL")));
}

#[tokio::test(start_paused = true)]
async fn a_cancel_that_nobody_listens_for_is_dropped_and_the_listener_goes_on() {
    let listening = Listening::start();
    listening.until_subscribed(1).await;
    listening.publish(cancel(&attempt(1), "CANCEL")).await;
    tokio::task::yield_now().await;
    let mut inbox = listening.notices.listen();
    let later = attempt(2);

    listening.publish(cancel(&later, "CANCEL")).await;

    assert_eq!(inbox.next().await, Some(notice(&later, "CANCEL")));
    assert!(!listening.listener.is_finished());
}

#[tokio::test(start_paused = true)]
async fn an_inbox_that_falls_behind_loses_the_oldest_cancels_and_never_blocks_the_listener() {
    let listening = Listening::start();
    let mut slow = listening.notices.listen();
    listening.until_subscribed(1).await;
    let total = NOTICE_CAPACITY + 10;
    let attempts: Vec<AttemptRef> = (0..total).map(|_| attempt(1)).collect();

    for stopped in &attempts {
        listening.publish(cancel(stopped, "CANCEL")).await;
        tokio::task::yield_now().await;
    }

    let mut received = Vec::new();
    while received.len() < NOTICE_CAPACITY {
        received.push(slow.next().await.unwrap().attempt);
    }
    assert_eq!(received, attempts[total - NOTICE_CAPACITY..]);
}

#[tokio::test(start_paused = true)]
async fn a_subscription_that_ends_is_made_again_after_the_retry_delay() {
    let listening = Listening::start();
    let mut inbox = listening.notices.listen();
    listening.until_subscribed(1).await;
    assert_eq!(listening.subscribes().len(), 1);

    listening.backend.end_subscriptions();
    listening.until_sleeping(1).await;
    listening
        .clock
        .advance(RETRY_AFTER.saturating_sub(Duration::from_millis(1)))
        .unwrap();
    tokio::task::yield_now().await;
    assert_eq!(
        (
            listening.backend.open_subscriptions(),
            listening.clock.sleepers()
        ),
        (0, 1),
        "not before the delay"
    );
    listening.clock.advance(Duration::from_millis(1)).unwrap();
    listening.until_subscribed(1).await;
    let stopped = attempt(1);
    listening.publish(cancel(&stopped, "CANCEL")).await;

    assert_eq!(
        listening.subscribes().len(),
        1,
        "exactly one new subscription"
    );
    assert_eq!(inbox.next().await, Some(notice(&stopped, "CANCEL")));
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_backend_refuses_is_tried_again_after_the_retry_delay() {
    let backend: &'static FakeBackend = Box::leak(Box::new(FakeBackend::new(backend_clock())));
    backend.fail(FailingMethod::Subscribe, 2);
    let clock: &'static ManualClock = Box::leak(Box::new(ManualClock::new(local_clock().now())));
    let node_id = NodeId::generate();
    let notices = StopNotices::new();
    let mut inbox = notices.listen();
    let following = notices.clone();
    tokio::spawn(
        async move { follow_stops(backend, clock, node_id, &following, RETRY_AFTER).await },
    );

    until_sleepers(clock, 1).await;
    assert_eq!(backend.take_calls().len(), 1, "the first attempt");
    clock.advance(RETRY_AFTER).unwrap();
    until_sleepers(clock, 1).await;
    assert_eq!(
        backend.take_calls().len(),
        1,
        "the second attempt, one delay after the first"
    );
    assert_eq!(
        backend.open_subscriptions(),
        0,
        "both attempts were refused"
    );
    clock.advance(RETRY_AFTER).unwrap();
    until_subscribed(backend, 1).await;
    let stopped = attempt(1);
    backend
        .notify(Channel::Node(node_id), cancel(&stopped, "CANCEL"))
        .await
        .unwrap();

    assert_eq!(inbox.next().await, Some(notice(&stopped, "CANCEL")));
}

#[tokio::test(start_paused = true)]
async fn a_follower_whose_wait_would_end_past_the_largest_time_ends_after_its_one_attempt() {
    let (logs, _logger) = logging();
    let backend: &'static FakeBackend = Box::leak(Box::new(FakeBackend::new(backend_clock())));
    backend.fail(FailingMethod::Subscribe, 1);
    let nearly_the_last = Ts::try_from(i64::MAX).unwrap();
    let clock: &'static ManualClock = Box::leak(Box::new(ManualClock::new(nearly_the_last)));
    let notices = StopNotices::new();
    let node_id = NodeId::generate();
    let listener = tokio::spawn(async move {
        follow_stops(backend, clock, node_id, &notices, RETRY_AFTER).await;
    });

    for _ in 0..YIELDS {
        if listener.is_finished() {
            break;
        }
        tokio::task::yield_now().await;
    }

    assert!(listener.is_finished(), "the follower never ended");
    assert_eq!((backend.take_calls().len(), clock.sleepers()), (1, 0));
    let said = logs.lines_with("this node stopped following the cancels of its attempts");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("ERROR"), "{}", said[0]);
}

async fn until_sleepers(clock: &ManualClock, sleepers: usize) {
    for _ in 0..YIELDS {
        if clock.sleepers() == sleepers {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the listener never had {sleepers} sleepers on the clock");
}

async fn until_subscribed(backend: &FakeBackend, subscriptions: usize) {
    for _ in 0..YIELDS {
        if backend.open_subscriptions() == subscriptions {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the listener never held {subscriptions} subscriptions");
}

#[tokio::test(start_paused = true)]
async fn an_inbox_ends_when_every_publisher_is_gone() {
    let notices = StopNotices::new();
    let mut inbox = notices.listen();

    drop(notices);

    assert_eq!(inbox.next().await, None);
}
