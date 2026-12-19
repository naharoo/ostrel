use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::armed_waits::{Armed, BODY_READ_LABEL, TOKEN_BODY_READ_LABEL, Waits as Announced};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::waits::{Wait, Waits};
use ostrel_gateway_proto::identifiers::Ts;

use super::{body_read_wait, edge_waits, edge_waits_on, http_waits_on};

const SLEEP: Duration = Duration::from_secs(10);

async fn waits_on(local: &Arc<ManualClock>) -> Waits {
    let backend = MemoryBackend::new(Arc::clone(local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));
    edge_waits(clock)
}

async fn asleep_until_the_clock_moves(wait: &Wait, local: &ManualClock) {
    let mut sleeping = wait.sleep(SLEEP);
    let polled = std::future::poll_fn(|context| Poll::Ready(sleeping.as_mut().poll(context))).await;
    assert_eq!(
        polled,
        Poll::Pending,
        "the sleep stands while the clock does"
    );
    assert_eq!(
        local.sleepers(),
        1,
        "the sleep is registered with the clock"
    );
    local
        .advance(SLEEP.saturating_sub(Duration::from_micros(1)))
        .unwrap();
    let polled = std::future::poll_fn(|context| Poll::Ready(sleeping.as_mut().poll(context))).await;
    assert_eq!(
        polled,
        Poll::Pending,
        "the sleep stands one microsecond short"
    );
    local.advance(Duration::from_micros(1)).unwrap();
    sleeping.await;
}

#[tokio::test]
async fn the_keepalive_wait_ends_when_the_nodes_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    asleep_until_the_clock_moves(&waits.keepalive, &local).await;
}

#[tokio::test]
async fn the_claim_wait_ends_when_the_nodes_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    asleep_until_the_clock_moves(&waits.claim, &local).await;
}

#[tokio::test]
async fn the_attachment_poll_wait_ends_when_the_nodes_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    asleep_until_the_clock_moves(&waits.attachment_poll, &local).await;
}

fn poll_once(sleeping: &mut ostrel_core::waits::Sleeping) -> Poll<()> {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    sleeping.as_mut().poll(&mut context)
}

#[tokio::test]
async fn a_sleep_ends_at_the_instant_it_was_made_plus_its_duration_whenever_it_is_first_polled() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    let handling = Duration::from_secs(4);
    let mut sleeping = waits.claim.sleep(SLEEP);

    local.advance(handling).unwrap();
    assert_eq!(poll_once(&mut sleeping), Poll::Pending);
    local
        .advance(
            SLEEP
                .saturating_sub(handling)
                .saturating_sub(Duration::from_micros(1)),
        )
        .unwrap();
    assert_eq!(
        poll_once(&mut sleeping),
        Poll::Pending,
        "the clock is one microsecond short of the instant the sleep was made for"
    );
    local.advance(Duration::from_micros(1)).unwrap();

    assert_eq!(
        poll_once(&mut sleeping),
        Poll::Ready(()),
        "a sleep counts from when it was made, not from the first time it was polled"
    );
}

fn entries_of(label: &str) -> Vec<Armed> {
    Announced::process()
        .snapshot()
        .into_iter()
        .filter(|(slot, _armed)| slot.label == label)
        .map(|(_slot, armed)| armed)
        .collect()
}

fn sleeps_under_its_own_label(wait: &Wait, kind: &str, id: &str) {
    let label = format!("{kind}:{id}");
    let instance = wait.for_instance(id);
    let mut sleeping = instance.sleep(SLEEP);

    assert_eq!(poll_once(&mut sleeping), Poll::Pending);

    assert_eq!(
        entries_of(&label),
        vec![Armed {
            generation: 1,
            asleep: true
        }],
        "the instance is asleep under its own label"
    );
    drop(sleeping);
    drop(instance);
    assert_eq!(
        entries_of(&label),
        Vec::new(),
        "the entry of an instance that ended is gone"
    );
}

#[tokio::test]
async fn the_keepalive_of_a_call_stream_sleeps_under_its_own_label_until_it_ends() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    sleeps_under_its_own_label(&waits.keepalive, "keepalive", "edge_waits_test_call_a");
}

#[tokio::test]
async fn the_claim_tick_of_a_session_sleeps_under_its_own_label_until_it_ends() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    sleeps_under_its_own_label(&waits.claim, "session-claim", "edge_waits_test_session_a");
}

#[tokio::test]
async fn the_deadline_of_a_heartbeat_step_sleeps_under_its_own_label_until_it_ends() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    sleeps_under_its_own_label(
        &waits.heartbeat_deadline,
        "session-heartbeat-deadline",
        "edge_waits_test_session_b",
    );
}

#[tokio::test]
async fn the_read_of_a_call_stream_sleeps_under_its_own_label_until_it_ends() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    sleeps_under_its_own_label(
        &waits.attachment_poll,
        "attachment-poll",
        "edge_waits_test_call_b",
    );
}

#[tokio::test]
async fn the_open_watch_of_a_call_stream_is_an_entry_under_its_own_label_until_it_ends() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    let label = "call-watch:edge_waits_test_call_c";

    let held = waits
        .call_watch
        .as_ref()
        .expect("the node marks open watches")
        .for_instance("edge_waits_test_call_c");

    assert_eq!(
        entries_of(label),
        vec![Armed {
            generation: 0,
            asleep: false
        }],
        "the watch is marked open and never asleep"
    );
    drop(held);
    assert_eq!(
        entries_of(label),
        Vec::new(),
        "the mark of a watch that ended is gone"
    );
}

async fn waits_that(announcing: bool, local: &Arc<ManualClock>) -> Waits {
    let backend = MemoryBackend::new(Arc::clone(local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));
    edge_waits_on(clock, announcing)
}

#[tokio::test]
async fn a_node_that_announces_no_instances_hands_waits_that_name_none_and_keeps_no_mark_of_open_watches()
 {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_that(false, &local).await;

    let held = [
        waits.keepalive.for_instance("edge_waits_test_quiet_a"),
        waits.claim.for_instance("edge_waits_test_quiet_a"),
        waits
            .attachment_poll
            .for_instance("edge_waits_test_quiet_a"),
    ];

    assert!(waits.call_watch.is_none(), "no mark of an open watch");
    for (kind, mut wait) in [
        ("keepalive", held[0].sleep(SLEEP)),
        ("session-claim", held[1].sleep(SLEEP)),
        ("attachment-poll", held[2].sleep(SLEEP)),
    ] {
        assert_eq!(poll_once(&mut wait), Poll::Pending);
        assert_eq!(
            entries_of(&format!("{kind}:edge_waits_test_quiet_a")),
            Vec::new(),
            "the {kind} of an instance is not announced"
        );
    }
    drop(held);
}

#[tokio::test]
async fn a_node_that_announces_instances_names_them_and_marks_open_watches() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_that(true, &local).await;

    let held = waits.keepalive.for_instance("edge_waits_test_loud_a");
    let mut sleeping = held.sleep(SLEEP);
    assert_eq!(poll_once(&mut sleeping), Poll::Pending);

    assert_eq!(
        entries_of("keepalive:edge_waits_test_loud_a"),
        vec![Armed {
            generation: 1,
            asleep: true
        }]
    );
    assert!(waits.call_watch.is_some(), "the mark of an open watch");
    drop(sleeping);
    drop(held);
}

async fn http_waits_that(
    announcing: bool,
    local: &Arc<ManualClock>,
) -> ostrel_edge_http::http_calls::HttpWaits {
    let backend = MemoryBackend::new(Arc::clone(local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));
    http_waits_on(clock, announcing)
}

#[tokio::test]
async fn the_hold_and_the_poll_of_an_http_request_sleep_under_the_label_of_their_call_until_they_end()
 {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = http_waits_that(true, &local).await;

    for (kind, wait) in [
        ("http-hold", &waits.hold),
        ("http-poll", &waits.poll),
        ("http-keepalive", &waits.keepalive),
    ] {
        let id = format!("edge_waits_test_http_{kind}");
        let label = format!("{kind}:{id}");
        let instance = wait.for_instance(&id);
        let mut sleeping = instance.sleep(SLEEP);

        assert_eq!(poll_once(&mut sleeping), Poll::Pending);

        assert_eq!(
            entries_of(&label),
            vec![Armed {
                generation: 1,
                asleep: true
            }],
            "the {kind} of a call is asleep under its own label"
        );
        drop(sleeping);
        drop(instance);
        assert_eq!(
            entries_of(&label),
            Vec::new(),
            "the entry of a {kind} that ended is gone"
        );
    }
}

#[tokio::test]
async fn a_node_that_announces_no_instances_names_none_of_the_waits_of_an_http_request() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = http_waits_that(false, &local).await;

    for (kind, wait) in [
        ("http-hold", &waits.hold),
        ("http-poll", &waits.poll),
        ("http-keepalive", &waits.keepalive),
    ] {
        let id = format!("edge_waits_test_http_quiet_{kind}");
        let instance = wait.for_instance(&id);
        let mut sleeping = instance.sleep(SLEEP);

        assert_eq!(poll_once(&mut sleeping), Poll::Pending);

        assert_eq!(entries_of(&format!("{kind}:{id}")), Vec::new());
    }
}

#[tokio::test]
async fn a_node_that_announces_instances_marks_the_open_watches_of_the_events_it_follows_and_one_that_does_not_marks_none()
 {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));

    assert!(http_waits_that(true, &local).await.call_watch.is_some());
    assert!(http_waits_that(false, &local).await.call_watch.is_none());
}

/// The slot of a label is shared by every sleep under it in the process, so the tests of the body read labels
/// are exact only in a process of their own, which is how nextest runs each of them.
#[tokio::test]
async fn the_body_read_wait_ends_when_the_nodes_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let backend = MemoryBackend::new(Arc::clone(&local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));

    asleep_until_the_clock_moves(&body_read_wait(clock, &BODY_READ_LABEL), &local).await;
}

#[tokio::test]
async fn the_body_read_wait_sleeps_under_its_label_until_the_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let backend = MemoryBackend::new(Arc::clone(&local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));
    let mut sleeping = body_read_wait(clock, &BODY_READ_LABEL).sleep(SLEEP);

    assert_eq!(poll_once(&mut sleeping), Poll::Pending);
    assert_eq!(
        entries_of(BODY_READ_LABEL),
        vec![Armed {
            generation: 1,
            asleep: true
        }],
        "the body read is asleep under its label"
    );

    local.advance(SLEEP).unwrap();
    assert_eq!(
        entries_of(BODY_READ_LABEL),
        vec![Armed {
            generation: 1,
            asleep: false
        }],
        "the move that reaches the wait is seen as awake at once"
    );
    assert_eq!(poll_once(&mut sleeping), Poll::Ready(()));
}

#[tokio::test]
async fn the_wait_of_the_token_endpoint_bodies_sleeps_under_a_label_of_its_own() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let backend = MemoryBackend::new(Arc::clone(&local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));
    let mut sleeping = body_read_wait(clock, &TOKEN_BODY_READ_LABEL).sleep(SLEEP);

    assert_eq!(poll_once(&mut sleeping), Poll::Pending);

    assert_ne!(TOKEN_BODY_READ_LABEL, BODY_READ_LABEL);
    assert_eq!(
        entries_of(TOKEN_BODY_READ_LABEL),
        vec![Armed {
            generation: 1,
            asleep: true
        }],
        "a token request that reads its body is asleep under the label of the token endpoint"
    );
}
