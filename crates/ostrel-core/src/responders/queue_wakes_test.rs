use std::collections::BTreeMap;
use std::sync::Arc;

use futures_util::{FutureExt as _, StreamExt as _};
use ostrel_backend::types::{Channel, Event, EventStream, QueueGroup, Seq};
use ostrel_backend::{Backend as _, Clock, ManualClock};
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};

use super::{ClaimOutcome, Enrollment, FeedTicket, QueueWakes};
use crate::responders::queue_watch::QueueWatch;
use crate::subscriptions::Subscriptions;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::backend_clock;

const CREATE: &str = "acme.orders.v1.Orders/Create";
const LOOKUP: &str = "acme.orders.v1.Orders/Lookup";
const R1: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const R2: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e02";
const R3: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e03";
const R4: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e04";

fn reg(text: &str) -> RegId {
    text.parse().expect("the test registration id is valid")
}

fn group(name: &str) -> GroupName {
    name.parse().expect("the test group name is valid")
}

fn op(name: &str) -> OpId {
    name.parse().expect("the test op is valid")
}

fn queue(name: &str) -> QueueGroup {
    QueueGroup::Group(group(name))
}

struct Held {
    enrollment: Enrollment,
    feed: Option<EventStream>,
}

/// A node with the registrations of the test, each with the feed the node gives it once it asked for it.
struct Node {
    wakes: Arc<QueueWakes>,
    clock: Arc<ManualClock>,
    backend: Arc<FakeBackend>,
    held: BTreeMap<RegId, Held>,
}

impl Node {
    fn new() -> Self {
        let clock = backend_clock();
        let backend = Arc::new(FakeBackend::new(Arc::clone(&clock)));
        backend.notifying();
        Self {
            wakes: Arc::new(QueueWakes::new(Arc::clone(&clock) as Arc<dyn Clock>)),
            clock,
            backend,
            held: BTreeMap::new(),
        }
    }

    /// A registration of `group_name` for `ops` that asked for its feed and has `credited`.
    async fn register(
        &mut self,
        id: &str,
        group_name: &str,
        ops: &[&str],
        credited: bool,
    ) -> Option<Held> {
        let ops: Vec<OpId> = ops.iter().map(|name| op(name)).collect();
        let enrollment = self.wakes.enroll(reg(id), &group(group_name), &ops);
        let subscriptions = Subscriptions::of_node(
            self.backend.capabilities(),
            ostrel_gateway_proto::identifiers::NodeId::generate(),
        );
        let channels: Vec<Channel> = ops
            .iter()
            .flat_map(|op| subscriptions.of_registration(op, &group(group_name)))
            .collect();
        let feed = self
            .wakes
            .open_feed(&*self.backend, enrollment.feed_ticket(), &channels)
            .await
            .expect("the node gives the registration its feed");
        enrollment.credited(credited);
        self.held.insert(
            reg(id),
            Held {
                enrollment,
                feed: Some(feed),
            },
        )
    }

    /// A registration that never asked for its feed.
    fn register_without_feed(&mut self, id: &str, group_name: &str, ops: &[&str]) {
        let ops: Vec<OpId> = ops.iter().map(|name| op(name)).collect();
        let enrollment = self.wakes.enroll(reg(id), &group(group_name), &ops);
        enrollment.credited(true);
        self.held.insert(
            reg(id),
            Held {
                enrollment,
                feed: None,
            },
        );
    }

    fn credited(&self, id: &str, credited: bool) {
        self.held[&reg(id)].enrollment.credited(credited);
    }

    fn enqueue(&self, operation: &str, queue_of: QueueGroup) {
        self.wakes.enqueued(&Event::Enqueued {
            op: op(operation),
            group: queue_of,
        });
    }

    /// The registrations whose feed has a wake ready, which reading takes from the feed.
    fn woken(&mut self) -> Vec<RegId> {
        self.held
            .iter_mut()
            .filter_map(|(id, held)| {
                let feed = held.feed.as_mut()?;
                matches!(feed.next().now_or_never(), Some(Some(_))).then_some(*id)
            })
            .collect()
    }

    fn claim(&self, id: &str, outcome: ClaimOutcome) {
        self.claim_began(id);
        self.claim_ended(id, outcome);
    }

    fn claim_began(&self, id: &str) {
        self.held[&reg(id)].enrollment.claim_began();
    }

    fn claim_repeated(&self, id: &str) {
        self.held[&reg(id)].enrollment.claim_repeated();
    }

    fn claim_ended(&self, id: &str, outcome: ClaimOutcome) {
        self.held[&reg(id)].enrollment.claim_ended(outcome);
    }

    fn leave(&mut self, id: &str) {
        drop(self.held.remove(&reg(id)));
    }
}

fn ids(texts: &[&str]) -> Vec<RegId> {
    texts.iter().map(|text| reg(text)).collect()
}

#[tokio::test(start_paused = true)]
async fn a_notification_wakes_one_registration_of_the_group_that_has_credits() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));

    assert_eq!(node.woken(), ids(&[R1]));
}

#[tokio::test(start_paused = true)]
async fn a_registration_without_credits_is_not_woken_and_the_next_with_credits_is() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], false).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));

    assert_eq!(node.woken(), ids(&[R2]));
}

#[tokio::test(start_paused = true)]
async fn nothing_is_woken_while_no_registration_has_credits_and_a_later_notification_wakes_the_one_granted()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], false).await;
    node.register(R2, "eu", &[CREATE], false).await;

    node.enqueue(CREATE, queue("eu"));
    let before_the_grant = node.woken();
    node.credited(R2, true);
    node.enqueue(CREATE, queue("eu"));

    assert_eq!((before_the_grant, node.woken()), (vec![], ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_registration_whose_feed_is_not_open_is_not_woken() {
    let mut node = Node::new();
    node.register_without_feed(R1, "eu", &[CREATE]);
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));

    assert_eq!(node.woken(), ids(&[R2]));
}

#[tokio::test(start_paused = true)]
async fn the_pick_goes_round_the_registrations_in_the_order_of_their_ids() {
    let mut node = Node::new();
    node.register(R3, "eu", &[CREATE], true).await;
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    let mut order = Vec::new();

    for _ in 0..4 {
        node.enqueue(CREATE, queue("eu"));
        let woken = node.woken();
        for id in &woken {
            node.claim(&id.to_string(), ClaimOutcome::TookNothing);
        }
        order.extend(woken);
    }

    assert_eq!(order, ids(&[R1, R2, R3, R1]));
}

#[tokio::test(start_paused = true)]
async fn the_rotation_of_an_op_is_not_moved_by_the_notifications_of_another() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE, LOOKUP], true).await;
    node.register(R2, "eu", &[CREATE, LOOKUP], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::TookNothing);
    node.enqueue(LOOKUP, queue("eu"));
    let second = node.woken();

    assert_eq!((first, second), (ids(&[R1]), ids(&[R1])));
}

#[tokio::test(start_paused = true)]
async fn a_notification_for_another_op_or_group_wakes_nothing() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;

    node.enqueue(LOOKUP, queue("eu"));
    node.enqueue(CREATE, queue("us"));
    node.wakes.enqueued(&Event::ContractsChanged {
        seq: Seq::default(),
    });

    assert_eq!(node.woken(), Vec::<RegId>::new());
}

#[tokio::test(start_paused = true)]
async fn a_notification_of_a_group_wakes_only_that_group_and_one_of_the_unassigned_queue_wakes_one_per_group()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "us", &[CREATE], true).await;
    node.register(R4, "us", &[CREATE], true).await;

    node.enqueue(CREATE, queue("us"));
    let of_us = node.woken();
    for id in &of_us {
        node.claim(&id.to_string(), ClaimOutcome::TookNothing);
    }
    node.enqueue(CREATE, QueueGroup::Unassigned);
    let unassigned = node.woken();

    assert_eq!((of_us, unassigned), (ids(&[R3]), ids(&[R1, R4])));
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_took_something_wakes_the_next_registration_and_one_that_took_nothing_wakes_no_one()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::Took(vec![op(CREATE)]));
    let second = node.woken();
    node.claim(R2, ClaimOutcome::TookNothing);
    let third = node.woken();

    assert_eq!((first, second, third), (ids(&[R1]), ids(&[R2]), vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_took_something_wakes_the_next_for_each_op_the_registration_serves() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE, LOOKUP], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[LOOKUP], true).await;

    node.enqueue(CREATE, queue("eu"));
    let _first = node.woken();
    node.claim(R1, ClaimOutcome::Took(vec![op(CREATE), op(LOOKUP)]));

    assert_eq!(node.woken(), ids(&[R2, R3]));
}

#[tokio::test(start_paused = true)]
async fn a_woken_registration_that_makes_no_claim_passes_the_wake_to_the_next() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::NotMade);

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_woken_registration_whose_claim_failed_passes_the_wake_to_the_next() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::Failed);

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_wake_that_every_registration_failed_on_stops_after_each_had_it_once() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    let mut had_it = Vec::new();

    node.enqueue(CREATE, queue("eu"));
    for _ in 0..4 {
        let woken = node.woken();
        for id in &woken {
            node.claim(&id.to_string(), ClaimOutcome::Failed);
        }
        had_it.extend(woken);
    }

    assert_eq!(had_it, ids(&[R1, R2, R3]));
}

#[tokio::test(start_paused = true)]
async fn the_only_registration_is_not_passed_its_own_wake() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::NotMade);

    assert_eq!((first, node.woken()), (ids(&[R1]), vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_stops_taking_credits_while_woken_passes_the_wake_to_the_next() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    node.credited(R1, false);

    assert_eq!(node.woken(), ids(&[R2]));
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_leaves_while_woken_passes_the_wake_to_the_next() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    node.leave(R1);

    assert_eq!(node.woken(), ids(&[R2]));
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_leaves_in_the_middle_of_its_claim_passes_the_wake_to_the_next() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim_began(R1);
    node.leave(R1);

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_leaves_without_a_wake_wakes_no_one() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.leave(R1);

    assert_eq!(node.woken(), Vec::<RegId>::new());
}

#[tokio::test(start_paused = true)]
async fn a_registration_whose_feed_is_dropped_while_woken_passes_the_wake_to_the_next() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    drop(
        node.held
            .get_mut(&reg(R1))
            .and_then(|held| held.feed.take()),
    );

    assert_eq!(node.woken(), ids(&[R2]));
}

#[tokio::test(start_paused = true)]
async fn a_second_notification_during_a_claim_wakes_another_idle_registration() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim_began(R1);
    node.enqueue(CREATE, queue("eu"));
    let second = node.woken();

    assert_eq!((first, second), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_second_notification_during_the_claim_of_the_only_registration_makes_it_claim_again() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim_began(R1);
    node.enqueue(CREATE, queue("eu"));
    let during = node.woken();
    node.claim_ended(R1, ClaimOutcome::TookNothing);
    let after = node.woken();

    assert_eq!((first, during, after), (ids(&[R1]), vec![], ids(&[R1])));
}

#[tokio::test(start_paused = true)]
async fn many_notifications_during_one_claim_leave_one_claim_owed_and_the_rest_to_the_other_registrations()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let _first = node.woken();
    node.claim_began(R1);
    node.enqueue(CREATE, queue("eu"));
    node.enqueue(CREATE, queue("eu"));
    node.enqueue(CREATE, queue("eu"));
    let during = node.woken();
    node.claim_ended(R1, ClaimOutcome::TookNothing);

    assert_eq!((during, node.woken()), (ids(&[R2]), ids(&[R1])));
}

#[tokio::test(start_paused = true)]
async fn a_wake_that_waits_for_a_claim_is_not_added_to_by_another_notification() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::TookNothing);

    assert_eq!((first, node.woken()), (ids(&[R1]), vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_was_not_woken_and_took_something_wakes_the_next_registration() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.claim(R1, ClaimOutcome::Took(vec![op(CREATE)]));

    assert_eq!(
        node.woken(),
        ids(&[R1, R2]).into_iter().skip(1).collect::<Vec<_>>()
    );
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_was_not_woken_and_made_no_claim_wakes_no_one() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.claim(R1, ClaimOutcome::NotMade);
    node.claim(R1, ClaimOutcome::Failed);

    assert_eq!(node.woken(), Vec::<RegId>::new());
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_consumes_a_wake_before_its_feed_is_read_leaves_no_second_wake() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    node.claim(R1, ClaimOutcome::TookNothing);

    assert_eq!(node.woken(), Vec::<RegId>::new());
}

#[tokio::test(start_paused = true)]
async fn a_notification_the_backend_published_wakes_one_registration_once_the_node_read_it() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.backend
        .notify(
            Channel::Queue {
                op: op(CREATE),
                group: queue("eu"),
            },
            Event::Enqueued {
                op: op(CREATE),
                group: queue("eu"),
            },
        )
        .await
        .expect("the fake publishes on a queue channel");
    let before_the_read = node.woken();
    node.wakes
        .dispatch_ready(&mut std::task::Context::from_waker(
            futures_util::task::noop_waker_ref(),
        ));

    assert_eq!((before_the_read, node.woken()), (vec![], ids(&[R1])));
}

#[tokio::test(start_paused = true)]
async fn registrations_that_share_channels_cost_the_backend_one_subscription() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;

    let subscriptions: Vec<_> = node
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Subscribe(channels) = call {
                Some(channels)
            } else {
                None
            }
        })
        .collect();

    assert_eq!(
        subscriptions,
        vec![vec![
            Channel::Queue {
                op: op(CREATE),
                group: queue("eu")
            },
            Channel::Queue {
                op: op(CREATE),
                group: QueueGroup::Unassigned
            },
        ]]
    );
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_hub_could_not_open_again_ends_the_feed_and_is_asked_for_by_the_registration()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.backend.fail(FailingMethod::Subscribe, 1);
    let serving = tokio::spawn({
        let wakes = Arc::clone(&node.wakes);
        let backend = Arc::clone(&node.backend);
        async move { wakes.serve(&*backend).await }
    });
    node.backend.end_subscriptions();
    let mut ended = None;
    let mut yields = 0;
    while ended != Some(Some(None)) {
        yields += 1;
        assert!(yields < 1000, "the feed never ended");
        tokio::task::yield_now().await;
        ended = node
            .held
            .get_mut(&reg(R1))
            .and_then(|held| held.feed.as_mut())
            .map(|feed| feed.next().now_or_never());
    }
    serving.abort();
    node.enqueue(CREATE, queue("eu"));
    let while_ended = node.woken();

    let channels = vec![
        Channel::Queue {
            op: op(CREATE),
            group: queue("eu"),
        },
        Channel::Queue {
            op: op(CREATE),
            group: QueueGroup::Unassigned,
        },
    ];
    let again = node
        .wakes
        .open_feed(
            &*node.backend,
            node.held[&reg(R1)].enrollment.feed_ticket(),
            &channels,
        )
        .await
        .expect("the node subscribes again");
    node.held.get_mut(&reg(R1)).expect("held").feed = Some(again);
    node.enqueue(CREATE, queue("eu"));

    assert_eq!(
        (ended, while_ended, node.woken()),
        (Some(Some(None)), vec![], ids(&[R1]))
    );
}

#[tokio::test(start_paused = true)]
async fn a_feed_of_a_registration_the_node_no_longer_holds_is_refused() {
    let node = Node::new();

    let refused = node
        .wakes
        .open_feed(&*node.backend, FeedTicket::unowned(reg(R1)), &[])
        .await
        .err();

    assert_eq!(
        refused.as_deref(),
        Some("the Session no longer holds the registration")
    );
}

#[tokio::test(start_paused = true)]
async fn the_subscription_of_the_last_registration_to_leave_is_let_go() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    let held = node.backend.open_subscriptions();

    node.leave(R1);

    assert_eq!((held, node.backend.open_subscriptions()), (1, 0));
}

#[tokio::test(start_paused = true)]
async fn the_watch_of_a_registration_reads_the_wake_the_node_gave_it() {
    let clock = backend_clock();
    let wakes = Arc::new(QueueWakes::new(Arc::clone(&clock) as Arc<dyn Clock>));
    let backend = FakeBackend::new(clock);
    backend.notifying();
    let subscriptions = Subscriptions::of_node(
        backend.capabilities(),
        ostrel_gateway_proto::identifiers::NodeId::generate(),
    );
    let mut watch =
        QueueWatch::of_registration(&subscriptions, reg(R1), &group("eu"), &[op(CREATE)]);
    watch.enroll_in(&wakes);
    let channels = watch
        .reopen_request()
        .expect("a closed watch asks for its feed");
    let ticket = watch
        .enrollment()
        .expect("a watch of a registration is enrolled")
        .feed_ticket();
    watch.reopened(wakes.open_feed(&backend, ticket, &channels).await);
    watch
        .enrollment()
        .expect("a watch of a registration is enrolled")
        .credited(true);

    wakes.enqueued(&Event::Enqueued {
        op: op(CREATE),
        group: queue("eu"),
    });
    let mut context = std::task::Context::from_waker(futures_util::task::noop_waker_ref());

    assert_eq!(
        watch.poll_enqueued(&mut context),
        std::task::Poll::Ready(())
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_spends_its_last_credit_in_its_claim_still_wakes_the_next_when_it_took_something()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim_began(R1);
    node.credited(R1, false);
    node.claim_ended(R1, ClaimOutcome::Took(vec![op(CREATE)]));

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_stopped_at_the_bound_of_a_turn_wakes_the_next_registration() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::Unfinished);

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_second_enrollment_of_a_registration_replaces_the_first_and_the_first_leaving_takes_nothing()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    let replaced = node.register(R1, "eu", &[CREATE], true).await;
    drop(replaced);

    node.enqueue(CREATE, queue("eu"));

    assert_eq!(node.woken(), ids(&[R1]));
}

#[tokio::test(start_paused = true)]
async fn the_wake_a_replaced_enrollment_held_goes_to_the_next_registration() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));

    let replaced = node.register(R1, "eu", &[CREATE], true).await;

    assert_eq!((replaced.is_some(), node.woken()), (true, ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_replaced_enrollment_changes_nothing_of_the_one_that_replaced_it() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    let replaced = node
        .register(R1, "eu", &[CREATE], true)
        .await
        .expect("the first enrollment was replaced");

    replaced.enrollment.credited(false);
    replaced.enrollment.claim_began();
    replaced.enrollment.claim_ended(ClaimOutcome::Failed);
    node.enqueue(CREATE, queue("eu"));

    assert_eq!(node.woken(), ids(&[R1]));
}

#[tokio::test(start_paused = true)]
async fn the_feed_a_replaced_enrollment_asks_for_is_refused_and_the_feed_of_the_one_that_replaced_it_stays()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    let replaced = node
        .register(R1, "eu", &[CREATE], true)
        .await
        .expect("the first enrollment was replaced");
    let channels = vec![
        Channel::Queue {
            op: op(CREATE),
            group: queue("eu"),
        },
        Channel::Queue {
            op: op(CREATE),
            group: QueueGroup::Unassigned,
        },
    ];

    let refused = node
        .wakes
        .open_feed(&*node.backend, replaced.enrollment.feed_ticket(), &channels)
        .await
        .err();
    node.enqueue(CREATE, queue("eu"));

    assert_eq!(
        (refused.as_deref(), node.woken()),
        (
            Some("the Session no longer holds the registration"),
            ids(&[R1])
        )
    );
}

const HOLD: std::time::Duration = QueueWakes::WAKE_HOLD;
const A_MICROSECOND: std::time::Duration = std::time::Duration::from_micros(1);

impl Node {
    /// What the node's pump does when the subscriptions of the node have nothing and time has passed.
    fn pump(&self) {
        self.wakes
            .dispatch_ready(&mut std::task::Context::from_waker(
                futures_util::task::noop_waker_ref(),
            ));
    }

    fn pass(&self, by: std::time::Duration) {
        self.clock.advance(by).expect("test time stays in range");
        self.pump();
    }
}

#[tokio::test(start_paused = true)]
async fn a_wake_held_for_the_whole_hold_without_a_claim_goes_to_the_next_registration() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();

    node.pass(HOLD);

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_wake_held_for_a_microsecond_less_than_the_hold_stays_with_its_registration() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();

    node.pass(HOLD.checked_sub(A_MICROSECOND).unwrap());
    let before = node.woken();
    node.pass(A_MICROSECOND);

    assert_eq!(
        (first, before, node.woken()),
        (ids(&[R1]), vec![], ids(&[R2]))
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_whose_claim_began_in_time_is_never_passed_on_by_the_hold() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.pass(HOLD.checked_sub(A_MICROSECOND).unwrap());
    node.claim_began(R1);

    node.pass(HOLD);

    assert_eq!((first, node.woken()), (ids(&[R1]), vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_wake_every_registration_held_for_the_whole_hold_goes_round_once_and_stops() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.pass(HOLD);
    let second = node.woken();
    node.pass(HOLD);
    let third = node.woken();
    node.pass(HOLD);

    assert_eq!(
        (first, second, third, node.woken()),
        (ids(&[R1]), ids(&[R2]), vec![], vec![])
    );
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_claims_after_its_wake_was_passed_on_does_not_pass_it_on_again() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    node.woken();
    node.pass(HOLD);
    let second = node.woken();

    node.claim(R1, ClaimOutcome::NotMade);

    assert_eq!((second, node.woken()), (ids(&[R2]), vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_claims_after_its_wake_was_passed_on_and_took_something_wakes_the_next()
{
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    node.woken();
    node.pass(HOLD);
    node.woken();

    node.claim(R1, ClaimOutcome::Took(vec![op(CREATE)]));

    assert_eq!(node.woken(), ids(&[R3]));
}

#[tokio::test(start_paused = true)]
async fn the_hub_that_serves_arms_a_timer_on_its_clock_for_a_held_wake_and_passes_it_when_the_clock_reaches_it()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    let serving = tokio::spawn({
        let wakes = Arc::clone(&node.wakes);
        let backend = Arc::clone(&node.backend);
        async move { wakes.serve(&*backend).await }
    });
    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    let mut yields = 0;
    while node.clock.sleepers() == 0 {
        yields += 1;
        assert!(yields < 1000, "the hub never waited on its clock");
        tokio::task::yield_now().await;
    }
    node.clock.advance(HOLD).expect("test time stays in range");
    let mut second = Vec::new();
    while second.is_empty() {
        yields += 1;
        assert!(yields < 2000, "the hub never passed the held wake on");
        tokio::task::yield_now().await;
        second = node.woken();
    }
    serving.abort();

    assert_eq!((first, second), (ids(&[R1]), ids(&[R2])));
}

#[cfg(feature = "test-clock")]
#[tokio::test(start_paused = true)]
async fn the_hub_announces_the_wait_for_a_held_wake_while_it_sleeps_and_not_after_it_passed_the_wake_on()
 {
    use crate::armed_waits::{Armed, QUEUE_WAKE_HOLD_LABEL, Slot, Waits};

    let announced = || {
        Waits::process()
            .snapshot()
            .get(&Slot {
                label: QUEUE_WAKE_HOLD_LABEL.to_owned(),
                id: 0,
            })
            .copied()
    };
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    let serving = tokio::spawn({
        let wakes = Arc::clone(&node.wakes);
        let backend = Arc::clone(&node.backend);
        async move { wakes.serve(&*backend).await }
    });
    node.enqueue(CREATE, queue("eu"));
    let mut yields = 0;
    while node.clock.sleepers() == 0 {
        yields += 1;
        assert!(yields < 1000, "the hub never waited on its clock");
        tokio::task::yield_now().await;
    }
    let asleep = announced();
    node.clock.advance(HOLD).expect("test time stays in range");
    while node.woken().is_empty() {
        yields += 1;
        assert!(yields < 2000, "the hub never passed the held wake on");
        tokio::task::yield_now().await;
    }
    let after = announced();
    serving.abort();

    assert_eq!(
        (asleep, after),
        (
            Some(Armed {
                generation: 1,
                asleep: true
            }),
            Some(Armed {
                generation: 1,
                asleep: false
            })
        )
    );
}

/// A failure bound on paused time: only reached by a wait that never ends.
const BOUND: std::time::Duration = std::time::Duration::from_secs(60);

fn channels_of(operation: &str) -> Vec<Channel> {
    vec![
        Channel::Queue {
            op: op(operation),
            group: queue("eu"),
        },
        Channel::Queue {
            op: op(operation),
            group: QueueGroup::Unassigned,
        },
    ]
}

fn subscribes(node: &Node) -> usize {
    node.backend
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, FakeCall::Subscribe(_)))
        .count()
}

fn opening_feed_of(node: &Node, id: &str) -> tokio::task::JoinHandle<Result<(), String>> {
    let enrollment = node.wakes.enroll(reg(id), &group("eu"), &[op(CREATE)]);
    let wakes = Arc::clone(&node.wakes);
    let backend = Arc::clone(&node.backend);
    tokio::spawn(async move {
        wakes
            .open_feed(&*backend, enrollment.feed_ticket(), &channels_of(CREATE))
            .await
            .map(|_feed| ())
    })
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_backend_has_not_opened_when_the_nodes_clock_reaches_the_bound_is_given_up()
 {
    let node = Node::new();
    let gate = node.backend.hold_next_subscribe();
    let opening = opening_feed_of(&node, R1);
    tokio::time::timeout(BOUND, gate.entered())
        .await
        .expect("the subscription was asked for");

    node.clock
        .advance(QueueWatch::OPEN_BOUND)
        .expect("test time stays in range");

    assert_eq!(
        tokio::time::timeout(BOUND, opening)
            .await
            .expect("the open ended once the clock reached the bound")
            .expect("the task ended"),
        Err("the Backend did not subscribe it in time".to_owned())
    );
    gate.release();
}

#[tokio::test(start_paused = true)]
async fn a_subscription_held_longer_than_the_bound_in_real_time_is_waited_for_while_the_nodes_clock_stands_still()
 {
    let node = Node::new();
    let gate = node.backend.hold_next_subscribe();
    let opening = opening_feed_of(&node, R1);
    tokio::time::timeout(BOUND, gate.entered())
        .await
        .expect("the subscription was asked for");

    tokio::time::sleep(QueueWatch::OPEN_BOUND * 4).await;
    assert!(
        !opening.is_finished(),
        "the bound is a time of the node's clock, which stood still"
    );
    gate.release();

    assert_eq!(
        tokio::time::timeout(BOUND, opening)
            .await
            .expect("the open ended once the Backend opened the subscription")
            .expect("the task ended"),
        Ok(())
    );
}

#[tokio::test(start_paused = true)]
async fn a_subscription_held_open_for_one_channel_does_not_delay_the_feed_of_a_registration_whose_channels_are_open()
 {
    let mut node = Node::new();
    node.register(R2, "eu", &[LOOKUP], true).await;
    let gate = node.backend.hold_next_subscribe();
    let holding = node.wakes.enroll(reg(R1), &group("eu"), &[op(CREATE)]);
    let opening = tokio::spawn({
        let wakes = Arc::clone(&node.wakes);
        let backend = Arc::clone(&node.backend);
        let ticket = holding.feed_ticket();
        async move {
            wakes
                .open_feed(&*backend, ticket, &channels_of(CREATE))
                .await
                .is_ok()
        }
    });
    tokio::time::timeout(BOUND, gate.entered())
        .await
        .expect("the subscription of the first registration was asked for");

    let second = tokio::time::timeout(
        std::time::Duration::from_millis(1),
        node.wakes.open_feed(
            &*node.backend,
            node.held[&reg(R2)].enrollment.feed_ticket(),
            &channels_of(LOOKUP),
        ),
    )
    .await
    .map(|opened| opened.is_ok());
    gate.release();

    assert_eq!(
        (second.ok(), opening.await.expect("the task ended")),
        (Some(true), true)
    );
}

#[tokio::test(start_paused = true)]
async fn registrations_that_open_a_shared_channel_together_cost_the_backend_one_subscription() {
    let node = Node::new();
    let gate = node.backend.hold_next_subscribe();
    let first = node.wakes.enroll(reg(R1), &group("eu"), &[op(CREATE)]);
    let second = node.wakes.enroll(reg(R2), &group("eu"), &[op(CREATE)]);
    let open = |ticket: FeedTicket| {
        let wakes = Arc::clone(&node.wakes);
        let backend = Arc::clone(&node.backend);
        tokio::spawn(async move {
            wakes
                .open_feed(&*backend, ticket, &channels_of(CREATE))
                .await
                .is_ok()
        })
    };
    let opening_first = open(first.feed_ticket());
    tokio::time::timeout(BOUND, gate.entered())
        .await
        .expect("the subscription was asked for");
    let opening_second = open(second.feed_ticket());
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    gate.release();

    assert_eq!(
        (
            opening_first.await.expect("the task ended"),
            opening_second.await.expect("the task ended"),
            subscribes(&node)
        ),
        (true, true, 1)
    );
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_backend_ended_is_opened_again_by_the_hub_and_wakes_one_registration_of_the_group()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    subscribes(&node);
    let serving = tokio::spawn({
        let wakes = Arc::clone(&node.wakes);
        let backend = Arc::clone(&node.backend);
        async move { wakes.serve(&*backend).await }
    });

    node.backend.end_subscriptions();
    let mut reopened = 0;
    let mut yields = 0;
    while reopened == 0 {
        yields += 1;
        assert!(yields < 1000, "the hub never subscribed again");
        tokio::task::yield_now().await;
        reopened += subscribes(&node);
    }
    let woken = node.woken();
    let still_open: Vec<bool> = node
        .held
        .values_mut()
        .filter_map(|held| held.feed.as_mut())
        .map(|feed| feed.next().now_or_never().is_none())
        .collect();
    serving.abort();

    assert_eq!(
        (reopened, woken, still_open),
        (1, ids(&[R1]), vec![true, true])
    );
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_hub_could_not_open_again_ends_the_feeds_so_that_the_registrations_ask_for_it()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.backend.fail(FailingMethod::Subscribe, 1);
    let serving = tokio::spawn({
        let wakes = Arc::clone(&node.wakes);
        let backend = Arc::clone(&node.backend);
        async move { wakes.serve(&*backend).await }
    });

    node.backend.end_subscriptions();
    let mut ended = None;
    let mut yields = 0;
    while ended != Some(Some(None)) {
        yields += 1;
        assert!(yields < 1000, "the feed never ended");
        tokio::task::yield_now().await;
        ended = node
            .held
            .get_mut(&reg(R1))
            .and_then(|held| held.feed.as_mut())
            .map(|feed| feed.next().now_or_never());
        if ended.is_none() {
            break;
        }
    }
    serving.abort();

    assert_eq!(ended, Some(Some(None)));
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_repeats_an_unanswered_claim_passes_its_wake_on_at_once() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim_repeated(R1);

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_repeat_that_replays_nothing_wakes_no_one_more_and_leaves_the_registration_idle() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    node.woken();
    node.claim_repeated(R1);
    node.woken();
    node.claim_ended(R1, ClaimOutcome::TookNothing);

    node.enqueue(CREATE, queue("eu"));

    assert_eq!(node.woken(), ids(&[R1]));
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_took_from_one_op_wakes_no_registration_of_the_ops_it_did_not_take_from() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE, LOOKUP], true).await;
    node.register(R2, "eu", &[LOOKUP], true).await;
    node.register(R3, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::Took(vec![op(CREATE)]));

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R3])));
}

#[tokio::test(start_paused = true)]
async fn a_wake_passed_on_reaches_a_registration_that_is_claiming_before_one_that_already_tried() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.claim_began(R2);

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::NotMade);
    node.claim_ended(R2, ClaimOutcome::TookNothing);

    assert_eq!((first, node.woken()), (ids(&[R1]), ids(&[R2])));
}

#[tokio::test(start_paused = true)]
async fn a_wake_every_registration_already_tried_is_dropped() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    node.woken();
    node.claim(R1, ClaimOutcome::NotMade);
    node.woken();
    node.claim(R2, ClaimOutcome::NotMade);

    assert_eq!(node.woken(), ids(&[]));
}

#[tokio::test(start_paused = true)]
async fn a_woken_registration_whose_claim_passed_over_an_invocation_passes_the_wake_to_the_next() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::PassedOver);
    let second = node.woken();
    node.claim(R2, ClaimOutcome::TookNothing);

    assert_eq!(
        (first, second, node.woken()),
        (ids(&[R1]), ids(&[R2]), vec![])
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_every_registration_passed_over_goes_round_once_and_stops() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::PassedOver);
    let second = node.woken();
    node.claim(R2, ClaimOutcome::PassedOver);
    let third = node.woken();
    node.claim(R3, ClaimOutcome::PassedOver);

    assert_eq!(
        (first, second, third, node.woken()),
        (ids(&[R1]), ids(&[R2]), ids(&[R3]), vec![])
    );
}

#[tokio::test(start_paused = true)]
async fn the_only_registration_that_passed_over_an_invocation_is_not_handed_its_own_wake() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::PassedOver);

    assert_eq!((first, node.woken()), (ids(&[R1]), vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_passed_over_an_invocation_and_answered_no_wake_wakes_no_one() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;

    node.claim(R1, ClaimOutcome::PassedOver);

    assert_eq!(node.woken(), vec![]);
}

#[tokio::test(start_paused = true)]
async fn an_unfinished_claim_that_answers_the_wake_of_an_unfinished_claim_wakes_no_one() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;

    node.enqueue(CREATE, queue("eu"));
    let first = node.woken();
    node.claim(R1, ClaimOutcome::Unfinished);
    let second = node.woken();
    node.claim(R2, ClaimOutcome::Unfinished);
    let third = node.woken();

    assert_eq!((first, second, third), (ids(&[R1]), ids(&[R2]), vec![]));
}

#[tokio::test(start_paused = true)]
async fn the_claims_that_go_on_from_a_wake_of_an_unfinished_claim_wake_no_one_either() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim(R1, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), ids(&[R2]));

    node.claim(R2, ClaimOutcome::Unfinished);
    let after_its_first = node.woken();
    node.claim(R2, ClaimOutcome::Unfinished);
    let after_its_second = node.woken();

    assert_eq!((after_its_first, after_its_second), (vec![], vec![]));
}

#[tokio::test(start_paused = true)]
async fn the_claims_that_go_on_from_a_plain_wake_keep_waking_the_next_registration() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));

    node.claim(R1, ClaimOutcome::Unfinished);
    let first = node.woken();
    node.claim(R1, ClaimOutcome::Unfinished);
    let second = node.woken();

    assert_eq!((first, second), (ids(&[R2]), ids(&[R3])));
}

#[tokio::test(start_paused = true)]
async fn a_claim_that_took_something_under_the_wake_of_an_unfinished_claim_wakes_the_next_as_for_any_wake()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim(R1, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), ids(&[R2]));

    node.claim(R2, ClaimOutcome::Took(vec![op(CREATE)]));
    let after_it_took = node.woken();
    node.claim(R3, ClaimOutcome::Unfinished);
    let after_the_next_stopped_at_the_bound = node.woken();

    assert_eq!(
        (after_it_took, after_the_next_stopped_at_the_bound),
        (ids(&[R3]), ids(&[R1])),
        "what it took is real work, so its wake is a plain one and the claim it feeds may wake the next"
    );
}

#[tokio::test(start_paused = true)]
async fn a_new_notification_after_an_unfinished_chain_starts_a_chain_that_wakes_the_next_again() {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim(R1, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), ids(&[R2]));
    node.claim(R2, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), vec![]);

    node.enqueue(CREATE, queue("eu"));
    let chosen = node.woken();
    node.claim(R3, ClaimOutcome::Unfinished);
    let next = node.woken();

    assert_eq!((chosen, next), (ids(&[R3]), ids(&[R1])));
}

#[tokio::test(start_paused = true)]
async fn a_backlog_no_registration_of_the_group_can_take_is_read_by_a_bounded_number_of_claims() {
    const REGISTRATIONS: [&str; 4] = [R1, R2, R3, R4];
    const CLAIMS_OF_A_CHAIN: usize = 4;
    const CAP: usize = 1_000;
    let mut node = Node::new();
    for id in REGISTRATIONS {
        node.register(id, "eu", &[CREATE], true).await;
    }
    node.enqueue(CREATE, queue("eu"));

    let mut claims = 0;
    'herd: loop {
        let woken = node.woken();
        if woken.is_empty() {
            break;
        }
        for id in woken {
            let text = id.to_string();
            for turn in 0..CLAIMS_OF_A_CHAIN {
                if claims == CAP {
                    break 'herd;
                }
                claims += 1;
                let outcome = if turn + 1 == CLAIMS_OF_A_CHAIN {
                    ClaimOutcome::TookNothing
                } else {
                    ClaimOutcome::Unfinished
                };
                node.claim(&text, outcome);
            }
        }
    }

    assert_eq!(
        (claims, node.woken()),
        (REGISTRATIONS.len() * CLAIMS_OF_A_CHAIN, vec![]),
        "the first chain wakes the other registrations once each, and their chains wake no one, so the claims stop"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unfinished_claim_that_passed_over_an_invocation_in_an_unfinished_chain_passes_its_wake_on()
 {
    let mut node = Node::new();
    node.register(R1, "eu", &[CREATE], true).await;
    node.register(R2, "eu", &[CREATE], true).await;
    node.register(R3, "eu", &[CREATE], true).await;
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim(R1, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), ids(&[R2]));

    node.claim(R2, ClaimOutcome::UnfinishedPassedOver);

    assert_eq!(
        node.woken(),
        ids(&[R3]),
        "what the claim skipped may be taken by another registration, which must be woken for it"
    );
}

fn nth(number: usize) -> String {
    format!("r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e{number:02x}")
}

#[tokio::test(start_paused = true)]
async fn the_registration_that_may_take_what_lies_behind_a_backlog_is_woken_without_waiting_for_a_tick()
 {
    const REGISTRATIONS: usize = 10;
    const PREFERRED: usize = 7;
    const CAP: usize = 200;
    let mut node = Node::new();
    for number in 1..=REGISTRATIONS {
        node.register(&nth(number), "eu", &[CREATE], true).await;
    }
    node.enqueue(CREATE, queue("eu"));

    let mut claims = 0;
    let mut taken_by = None;
    'rounds: loop {
        let woken = node.woken();
        if woken.is_empty() {
            break;
        }
        for id in woken {
            let text = id.to_string();
            let outcomes = if text == nth(PREFERRED) && taken_by.is_none() {
                vec![ClaimOutcome::Took(vec![op(CREATE)])]
            } else if taken_by.is_some() {
                vec![ClaimOutcome::Unfinished, ClaimOutcome::TookNothing]
            } else {
                vec![ClaimOutcome::Unfinished, ClaimOutcome::PassedOver]
            };
            for outcome in outcomes {
                if claims == CAP {
                    break 'rounds;
                }
                claims += 1;
                if matches!(outcome, ClaimOutcome::Took(_)) {
                    taken_by = Some(text.clone());
                }
                node.claim(&text, outcome);
            }
        }
    }

    assert_eq!(
        taken_by,
        Some(nth(PREFERRED)),
        "the call that only the preferred registration may take reaches it from one notification, with {claims} claims, without a claim tick"
    );
    assert!(claims < CAP, "and the claims end: {claims}");
}

#[tokio::test(start_paused = true)]
async fn a_fed_wake_that_arrives_while_a_plain_chain_claims_does_not_make_it_an_unfinished_chain() {
    let mut node = Node::new();
    for id in [R1, R2, R3] {
        node.register(id, "eu", &[CREATE], true).await;
    }
    node.credited(R3, false);
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim_began(R1);
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R2]));
    node.claim_began(R2);
    node.claim_ended(R2, ClaimOutcome::Unfinished);
    node.claim_ended(R1, ClaimOutcome::Unfinished);
    assert_eq!(
        node.woken(),
        ids(&[R1, R2]),
        "the fed wake of R2 reached R1 while it claimed, so it claims again; R1's own claim woke R2"
    );
    node.credited(R3, true);

    node.claim(R1, ClaimOutcome::Unfinished);

    assert_eq!(
        node.woken(),
        ids(&[R3]),
        "R1's chain was begun by a plain wake and stays plain: a wake that arrives meanwhile does not change what its claims do"
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_that_an_unfinished_claim_made_keeps_what_it_was_when_it_is_passed_on() {
    let mut node = Node::new();
    for id in [R1, R2, R3, R4] {
        node.register(id, "eu", &[CREATE], true).await;
    }
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim(R1, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), ids(&[R2]));
    node.claim(R2, ClaimOutcome::NotMade);
    assert_eq!(node.woken(), ids(&[R3]));

    node.claim(R3, ClaimOutcome::Unfinished);

    assert_eq!(
        node.woken(),
        vec![],
        "the wake R2 passed on is still the wake of an unfinished claim, so R3's chain wakes no one"
    );
}

#[tokio::test(start_paused = true)]
async fn a_plain_wake_ends_the_unfinished_chain_of_a_registration_that_was_in_one() {
    let mut node = Node::new();
    for id in [R1, R2, R3] {
        node.register(id, "eu", &[CREATE], true).await;
    }
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim(R1, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), ids(&[R2]));
    node.claim(R2, ClaimOutcome::Unfinished);
    node.credited(R1, false);
    node.credited(R3, false);
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(
        node.woken(),
        ids(&[R2]),
        "the plain wake reaches R2, which was in an unfinished chain"
    );
    node.credited(R3, true);

    node.claim(R2, ClaimOutcome::Unfinished);

    assert_eq!(
        node.woken(),
        ids(&[R3]),
        "real work is never held back: R2's chain is a plain one again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_claim_with_no_wake_after_an_unfinished_chain_ended_begins_a_plain_chain() {
    let mut node = Node::new();
    for id in [R1, R2, R3] {
        node.register(id, "eu", &[CREATE], true).await;
    }
    node.enqueue(CREATE, queue("eu"));
    assert_eq!(node.woken(), ids(&[R1]));
    node.claim(R1, ClaimOutcome::Unfinished);
    assert_eq!(node.woken(), ids(&[R2]));
    node.claim(R2, ClaimOutcome::Unfinished);
    node.claim(R2, ClaimOutcome::TookNothing);

    node.claim(R2, ClaimOutcome::Unfinished);

    assert_eq!(
        node.woken(),
        ids(&[R3]),
        "a claim of a claim tick, begun by no wake, is a plain chain whatever chain the registration was in"
    );
}
