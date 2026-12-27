use std::future::poll_fn;
use std::sync::Arc;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::RegId;
use ostrel_values::{NodeId, Ts};

use super::*;
use crate::conformance::recording_backend::{RECORDING_CAPABILITIES, RecordingBackend};
use crate::conformance::{Hold, PassOf, call_every_method};
use crate::types::{AuditEvent, ClaimId, ClaimRequest, ExpiryKind, SessionId, SweepKind};
use crate::{Clock, ManualClock};

fn faulty() -> FaultyBackend<RecordingBackend> {
    let clock = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
    FaultyBackend::new(RecordingBackend::new(clock))
}

fn contracts_changed(seq: u64) -> Event {
    Event::ContractsChanged {
        seq: Seq::from(seq),
    }
}

async fn next_event(events: &mut EventStream) -> Option<Event> {
    poll_fn(|cx| events.as_mut().poll_next(cx)).await
}

async fn claim_expired(backend: &FaultyBackend<RecordingBackend>) -> Result<Vec<Expired>> {
    backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::CallDeadline,
            1,
            Duration::from_secs(30),
        )
        .await
}

fn claim_request() -> ClaimRequest {
    ClaimRequest {
        claim_id: ClaimId::try_from("claim-1").unwrap(),
        reg_id: RegId::generate(),
        session_id: SessionId::try_from("session-1").unwrap(),
        node_id: NodeId::generate(),
        max: 1,
        lease_ttl: Duration::from_secs(30),
        continuation: None,
    }
}

fn is_injected_unavailability(error: &BackendError) -> bool {
    match error {
        BackendError::NotExecuted { source } => {
            source.downcast_ref::<InjectedFault>() == Some(&InjectedFault::Unavailable)
        }
        BackendError::Ambiguous { .. }
        | BackendError::Conflict { .. }
        | BackendError::Invalid { .. }
        | BackendError::Internal { .. } => false,
    }
}

#[tokio::test]
async fn forwards_every_method_to_the_wrapped_backend_once() {
    let backend = faulty();

    let called = call_every_method(&backend).await;

    let methods: Vec<&str> = called.iter().map(|call| call.method).collect();
    assert_eq!(backend.inner().calls(), methods);
}

#[tokio::test]
async fn returns_the_wrapped_backends_results_without_faults() {
    let backend = faulty();
    backend
        .inner()
        .clock()
        .advance(Duration::from_secs(7))
        .unwrap();

    let now = backend.now().await.unwrap();

    assert_eq!(now, backend.inner().clock().now());
}

#[tokio::test]
async fn returns_the_wrapped_backends_errors_without_faults() {
    let backend = faulty();

    let error = backend.nodes().await.unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "nodes is not scripted"),
        "{error:?}"
    );
}

#[test]
fn reports_the_wrapped_backends_capabilities() {
    let backend = faulty();

    assert_eq!(backend.capabilities(), &RECORDING_CAPABILITIES);
}

#[tokio::test]
async fn an_unavailable_backend_fails_the_next_n_calls_without_executing_them() {
    let backend = faulty();
    backend.faults().make_unavailable(2);

    let first = backend.now().await.unwrap_err();
    let second = backend.now().await.unwrap_err();

    assert!(is_injected_unavailability(&first), "{first:?}");
    assert!(is_injected_unavailability(&second), "{second:?}");
    assert_eq!(backend.inner().calls(), Vec::<&str>::new());
}

#[tokio::test]
async fn an_unavailable_backend_recovers_after_n_calls() {
    let backend = faulty();
    backend.faults().make_unavailable(1);
    backend.now().await.unwrap_err();

    let recovered = backend.now().await;

    assert!(matches!(recovered, Ok(now) if now == backend.inner().clock().now()));
    assert_eq!(backend.inner().calls(), vec!["now"]);
}

#[tokio::test]
async fn injected_unavailability_is_retryable_and_proves_nothing_executed() {
    let backend = faulty();
    backend.faults().make_unavailable(1);

    let error = backend.now().await.unwrap_err();

    assert!(error.is_retryable());
    assert!(error.proves_not_executed());
}

#[tokio::test]
async fn unavailability_applies_to_every_method() {
    let backend = faulty();
    backend.faults().make_unavailable(u32::MAX);

    let called = call_every_method(&backend).await;

    for call in &called {
        let error = call.result.as_ref().unwrap_err();
        assert!(
            is_injected_unavailability(error),
            "{}: {error:?}",
            call.method
        );
    }
    assert_eq!(backend.inner().calls(), Vec::<&str>::new());
}

#[tokio::test]
async fn a_duplicated_call_executes_twice() {
    let backend = faulty();
    backend.faults().duplicate(1);

    backend
        .notify(Channel::Contracts, contracts_changed(1))
        .await
        .unwrap();

    assert_eq!(backend.inner().calls(), vec!["notify", "notify"]);
}

#[tokio::test]
async fn a_duplicated_call_returns_the_result_of_its_second_execution() {
    let backend = faulty();
    backend.faults().duplicate(1);

    let claimed = claim_expired(&backend).await.unwrap();

    let ids: Vec<&str> = claimed
        .iter()
        .map(|expired| expired.id().as_str())
        .collect();
    assert_eq!(ids, vec!["expiry-2"]);
}

#[tokio::test]
async fn duplication_ends_after_n_calls() {
    let backend = faulty();
    backend.faults().duplicate(1);
    backend.now().await.unwrap();

    backend.now().await.unwrap();

    assert_eq!(backend.inner().calls(), vec!["now", "now", "now"]);
}

#[tokio::test]
async fn a_dropped_expiry_claim_executes_and_returns_nothing() {
    let backend = faulty();
    backend.faults().drop_claims(1);

    let claimed = claim_expired(&backend).await.unwrap();

    assert_eq!(claimed, Vec::new());
    assert_eq!(backend.inner().calls(), vec!["claim_expired"]);
}

#[tokio::test]
async fn a_dropped_invocation_claim_executes_and_returns_nothing() {
    let backend = faulty();
    backend.faults().drop_claims(1);

    let claimed = backend.claim_invocations(claim_request()).await.unwrap();

    assert_eq!(claimed, Claimed::default());
    assert_eq!(backend.inner().calls(), vec!["claim_invocations"]);
}

#[tokio::test]
async fn claims_are_returned_again_after_n_dropped_claims() {
    let backend = faulty();
    backend.faults().drop_claims(1);
    claim_expired(&backend).await.unwrap();

    let claimed = claim_expired(&backend).await.unwrap();

    let ids: Vec<&str> = claimed
        .iter()
        .map(|expired| expired.id().as_str())
        .collect();
    assert_eq!(ids, vec!["expiry-2"]);
}

#[tokio::test]
async fn methods_other_than_claims_do_not_use_up_dropped_claims() {
    let backend = faulty();
    backend.faults().drop_claims(1);
    backend.now().await.unwrap();

    let claimed = claim_expired(&backend).await.unwrap();

    assert_eq!(claimed, Vec::new());
}

#[tokio::test]
async fn an_unavailable_claim_does_not_use_up_a_dropped_claim() {
    let backend = faulty();
    backend.faults().make_unavailable(1);
    backend.faults().drop_claims(1);
    claim_expired(&backend).await.unwrap_err();

    let claimed = claim_expired(&backend).await.unwrap();

    assert_eq!(claimed, Vec::new());
    assert_eq!(backend.inner().calls(), vec!["claim_expired"]);
}

#[tokio::test]
async fn a_subscription_delivers_notifications_without_faults() {
    let backend = faulty();
    backend
        .notify(Channel::Contracts, contracts_changed(1))
        .await
        .unwrap();

    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    assert_eq!(next_event(&mut events).await, Some(contracts_changed(1)));
    assert_eq!(next_event(&mut events).await, None);
}

#[tokio::test]
async fn dropped_notifications_never_reach_a_subscriber() {
    let backend = faulty();
    backend
        .notify(Channel::Contracts, contracts_changed(1))
        .await
        .unwrap();
    backend.faults().drop_notifications();

    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    assert_eq!(next_event(&mut events).await, None);
    assert_eq!(backend.inner().calls(), vec!["notify", "subscribe"]);
}

#[tokio::test]
async fn notifications_dropped_after_subscribing_do_not_reach_the_subscriber() {
    let backend = faulty();
    for seq in 1..=2 {
        backend
            .notify(Channel::Contracts, contracts_changed(seq))
            .await
            .unwrap();
    }
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    backend.faults().drop_notifications();

    assert_eq!(next_event(&mut events).await, None);
}

#[tokio::test]
async fn notifications_reach_the_subscriber_again_once_delivered() {
    let backend = faulty();
    for seq in 1..=2 {
        backend
            .notify(Channel::Contracts, contracts_changed(seq))
            .await
            .unwrap();
    }
    let mut events = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    backend.faults().drop_notifications();
    let while_dropped = backend.faults().notification_delivery();

    backend.faults().deliver_notifications();

    assert_eq!(while_dropped, NotificationDelivery::Dropped);
    assert_eq!(next_event(&mut events).await, Some(contracts_changed(1)));
}

#[tokio::test]
async fn an_unavailable_subscribe_fails_without_subscribing() {
    let backend = faulty();
    backend.faults().make_unavailable(1);

    let subscribed = backend.subscribe(&[Channel::Contracts]).await;

    assert!(matches!(subscribed, Err(BackendError::NotExecuted { .. })));
    assert_eq!(backend.inner().calls(), Vec::<&str>::new());
}

#[tokio::test]
async fn a_call_held_at_the_gate_reaches_the_backend_only_once_released() {
    let backend = Arc::new(faulty());
    let hold = backend.faults().hold_calls();
    let claim = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move { claim_expired(&backend).await }
    });

    arrived(&hold, 1).await;

    assert_eq!(hold.calls(), 1);
    assert_eq!(backend.inner().calls(), Vec::<&str>::new());
    hold.release();
    assert_eq!(claim.await.unwrap().unwrap().len(), 1);
    assert_eq!(backend.inner().calls(), vec!["claim_expired"]);
}

#[tokio::test]
async fn a_released_gate_lets_every_later_call_through_and_counts_it() {
    let backend = faulty();
    let hold = backend.faults().hold_calls();
    hold.release();

    claim_expired(&backend).await.unwrap();
    claim_expired(&backend).await.unwrap();

    assert_eq!(hold.calls(), 2);
    assert_eq!(
        backend.inner().calls(),
        vec!["claim_expired", "claim_expired"]
    );
}

#[tokio::test]
async fn the_gate_counts_nothing_before_it_is_installed() {
    let backend = faulty();
    claim_expired(&backend).await.unwrap();

    let hold = backend.faults().hold_calls();

    assert_eq!(hold.calls(), 0);
}

#[tokio::test]
async fn a_new_gate_replaces_the_one_installed_before() {
    let backend = faulty();
    let replaced = backend.faults().hold_calls();
    let current = backend.faults().hold_calls();
    current.release();

    claim_expired(&backend).await.unwrap();

    assert_eq!((replaced.calls(), current.calls()), (0, 1));
}

#[tokio::test]
async fn waiting_for_calls_that_already_arrived_returns_at_once() {
    let backend = faulty();
    let hold = backend.faults().hold_calls();
    hold.release();
    claim_expired(&backend).await.unwrap();

    arrived(&hold, 1).await;
}

/// Waits until `calls` calls reached the gate, and fails if they do not within a bound.
async fn arrived(hold: &Hold, calls: usize) {
    tokio::time::timeout(Duration::from_secs(20), hold.until_calls(calls))
        .await
        .unwrap_or_else(|_stalled| {
            panic!("{calls} calls never reached the gate, {} did", hold.calls())
        });
}

#[tokio::test]
async fn a_subscription_held_at_its_gate_reaches_the_backend_only_once_released_and_other_calls_pass()
 {
    let backend = Arc::new(faulty());
    let hold = backend.faults().hold_subscriptions();
    let subscribing = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move { backend.subscribe(&[Channel::Contracts]).await.map(drop) }
    });

    arrived(&hold, 1).await;
    claim_expired(&backend).await.unwrap();

    assert_eq!(backend.inner().calls(), vec!["claim_expired"]);
    hold.release();
    subscribing.await.unwrap().unwrap();
    assert_eq!(backend.inner().calls(), vec!["claim_expired", "subscribe"]);
    assert_eq!(hold.calls(), 1);
}

#[tokio::test]
async fn the_subscription_gate_counts_only_subscriptions() {
    let backend = faulty();
    let hold = backend.faults().hold_subscriptions();
    hold.release();

    claim_expired(&backend).await.unwrap();
    assert_eq!(hold.calls(), 0);
    let _first = backend.subscribe(&[Channel::Contracts]).await.unwrap();
    let _second = backend.subscribe(&[Channel::Contracts]).await.unwrap();

    assert_eq!(hold.calls(), 2);
}

#[tokio::test]
async fn an_audit_append_held_at_its_gate_reaches_the_backend_only_once_released_and_other_calls_pass()
 {
    let backend = Arc::new(faulty());
    let hold = backend.faults().hold_audit_appends();
    let appending = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move { backend.append_audit(AuditEvent::default()).await }
    });

    arrived(&hold, 1).await;
    claim_expired(&backend).await.unwrap();

    assert_eq!(backend.inner().calls(), vec!["claim_expired"]);
    hold.release();
    assert!(
        appending.await.unwrap().is_err(),
        "the recording Backend refuses every call it is not scripted for"
    );
    assert_eq!(
        backend.inner().calls(),
        vec!["claim_expired", "append_audit"]
    );
    assert_eq!(hold.calls(), 1);
}

#[tokio::test]
async fn the_audit_gate_counts_only_audit_appends() {
    let backend = faulty();
    let hold = backend.faults().hold_audit_appends();
    hold.release();

    claim_expired(&backend).await.unwrap();
    assert_eq!(hold.calls(), 0);
    drop(backend.append_audit(AuditEvent::default()).await);
    drop(backend.append_audit(AuditEvent::default()).await);

    assert_eq!(hold.calls(), 2);
}

#[tokio::test]
async fn a_record_read_held_at_its_gate_reaches_the_backend_only_once_released_and_other_calls_pass()
 {
    let backend = Arc::new(faulty());
    let hold = backend.faults().hold_record_reads();
    let reading = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move { backend.call(&CallId::generate()).await }
    });

    arrived(&hold, 1).await;
    claim_expired(&backend).await.unwrap();

    assert_eq!(backend.inner().calls(), vec!["claim_expired"]);
    hold.release();
    assert!(matches!(
        reading.await.unwrap(),
        Err(BackendError::Invalid { .. })
    ));
    assert_eq!(backend.inner().calls(), vec!["claim_expired", "call"]);
    assert_eq!(hold.calls(), 1);
}

#[tokio::test]
async fn the_record_read_gate_counts_only_record_reads() {
    let backend = faulty();
    let hold = backend.faults().hold_record_reads();
    hold.release();

    claim_expired(&backend).await.unwrap();
    assert_eq!(hold.calls(), 0);
    assert!(matches!(
        backend.call(&CallId::generate()).await,
        Err(BackendError::Invalid { .. })
    ));

    assert_eq!(hold.calls(), 1);
}

/// What the recording Backend answers a sweep it was not scripted for, which is what reaching it looks like.
const NOT_SCRIPTED: &str = "backend rejected the request as invalid: sweep is not scripted";

#[tokio::test]
async fn a_panic_set_on_a_reaper_kind_panics_its_claim_and_no_other_kind() {
    let backend = Arc::new(faulty());
    backend
        .faults()
        .panic_pass_of(PassOf::Reaper(ExpiryKind::Queue), 1);
    let claim = |kind| {
        let backend = Arc::clone(&backend);
        tokio::spawn(async move {
            backend
                .claim_expired(ClaimId::generate(), kind, 1, Duration::from_secs(30))
                .await
        })
    };

    let other = claim(ExpiryKind::Dispatch).await;
    let panicked = claim(ExpiryKind::Queue).await;
    let after = claim(ExpiryKind::Queue).await;

    assert_eq!(
        other.expect("the other kind ran").expect("answered").len(),
        1
    );
    assert!(panicked.expect_err("the claim panicked").is_panic());
    assert_eq!(
        after.expect("the panic was spent").expect("answered").len(),
        1
    );
}

#[tokio::test]
async fn a_panic_set_after_the_claim_of_a_reaper_kind_leaves_the_entries_claimed() {
    let backend = Arc::new(faulty());
    backend.faults().panic_after_claim_of(ExpiryKind::Queue, 1);
    let claim = |kind| {
        let backend = Arc::clone(&backend);
        tokio::spawn(async move {
            backend
                .claim_expired(ClaimId::generate(), kind, 1, Duration::from_secs(30))
                .await
        })
    };

    let other = claim(ExpiryKind::Dispatch).await;
    let panicked = claim(ExpiryKind::Queue).await;
    let hidden = claim(ExpiryKind::Queue).await;

    assert_eq!(
        other.expect("the other kind ran").expect("answered").len(),
        1
    );
    assert!(panicked.expect_err("the claim panicked").is_panic());
    assert_eq!(
        hidden
            .expect("the panic was spent")
            .expect("answered")
            .len(),
        1
    );
    assert_eq!(
        backend.inner().calls(),
        vec!["claim_expired", "claim_expired", "now", "claim_expired"],
        "the claim that panicked reached the Backend first, which a panic at the start of the pass never does, and the Backend was then asked the time"
    );
    assert_eq!(backend.faults().claims_to_panic_of(ExpiryKind::Queue), 0);
}

#[tokio::test]
async fn a_panic_set_after_the_claim_of_a_reaper_kind_records_the_time_the_claim_took_its_entries()
{
    let clock = Arc::new(ManualClock::new(Ts::UNIX_EPOCH));
    let backend = Arc::new(FaultyBackend::new(RecordingBackend::new(Arc::clone(
        &clock,
    ))));
    backend.faults().panic_after_claim_of(ExpiryKind::Queue, 1);
    let claim = |kind| {
        let backend = Arc::clone(&backend);
        tokio::spawn(async move {
            backend
                .claim_expired(ClaimId::generate(), kind, 1, Duration::from_secs(30))
                .await
        })
    };
    assert_eq!(backend.faults().claimed_at_of(ExpiryKind::Queue), None);
    clock
        .advance(Duration::from_secs(7))
        .expect("the clock advances");

    let other = claim(ExpiryKind::Dispatch).await;
    assert_eq!(backend.faults().claimed_at_of(ExpiryKind::Queue), None);
    let panicked = claim(ExpiryKind::Queue).await;
    clock
        .advance(Duration::from_secs(5))
        .expect("the clock advances");
    let after = claim(ExpiryKind::Queue).await;

    assert!(other.expect("the other kind ran").is_ok());
    assert!(panicked.expect_err("the claim panicked").is_panic());
    assert!(after.expect("the panic was spent").is_ok());
    assert_eq!(
        backend.faults().claimed_at_of(ExpiryKind::Queue),
        Some(Ts::try_from(7_000_000).expect("an instant"))
    );
    assert_eq!(backend.faults().claimed_at_of(ExpiryKind::Dispatch), None);
}

#[tokio::test]
async fn a_panic_set_on_a_sweeper_kind_panics_its_sweep_and_no_other_kind() {
    let backend = Arc::new(faulty());
    backend
        .faults()
        .panic_pass_of(PassOf::Sweeper(SweepKind::Calls), 1);
    let sweep = |kind| {
        let backend = Arc::clone(&backend);
        tokio::spawn(async move { backend.sweep(kind, 10).await })
    };

    let other = sweep(SweepKind::Nodes).await;
    let panicked = sweep(SweepKind::Calls).await;

    assert_eq!(
        other
            .expect("the other kind ran")
            .map_err(|error| error.to_string()),
        Err(NOT_SCRIPTED.to_owned())
    );
    assert!(panicked.expect_err("the sweep panicked").is_panic());
}

#[tokio::test]
async fn a_block_set_on_one_reaper_kind_holds_that_claim_and_lets_the_others_through() {
    let backend = Arc::new(faulty());
    let block = backend
        .faults()
        .block_pass_of(PassOf::Reaper(ExpiryKind::Queue));
    let blocked = tokio::task::spawn_blocking({
        let backend = Arc::clone(&backend);
        let runtime = tokio::runtime::Handle::current();
        move || {
            runtime.block_on(backend.claim_expired(
                ClaimId::generate(),
                ExpiryKind::Queue,
                1,
                Duration::from_secs(30),
            ))
        }
    });
    tokio::time::timeout(Duration::from_secs(20), block.until_entered(1))
        .await
        .expect("the claim entered the block");

    let other = backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Dispatch,
            1,
            Duration::from_secs(30),
        )
        .await;

    assert_eq!(other.expect("the other kind passed").len(), 1);
    assert!(!blocked.is_finished());
    block.release();
    assert_eq!(blocked.await.expect("joined").expect("answered").len(), 1);
}

#[tokio::test]
async fn a_block_set_on_a_sweeper_kind_holds_that_sweep_only() {
    let backend = Arc::new(faulty());
    let block = backend
        .faults()
        .block_pass_of(PassOf::Sweeper(SweepKind::Calls));
    let blocked = tokio::task::spawn_blocking({
        let backend = Arc::clone(&backend);
        let runtime = tokio::runtime::Handle::current();
        move || runtime.block_on(backend.sweep(SweepKind::Calls, 10))
    });
    tokio::time::timeout(Duration::from_secs(20), block.until_entered(1))
        .await
        .expect("the sweep entered the block");

    let other = backend.sweep(SweepKind::Nodes, 10).await;

    assert_eq!(
        other.map_err(|error| error.to_string()),
        Err(NOT_SCRIPTED.to_owned())
    );
    assert!(!blocked.is_finished());
    block.release();
    assert_eq!(
        blocked
            .await
            .expect("joined")
            .map_err(|error| error.to_string()),
        Err(NOT_SCRIPTED.to_owned())
    );
}

#[tokio::test]
async fn a_hold_set_on_one_reaper_kind_holds_that_claim_only_until_released() {
    let backend = Arc::new(faulty());
    let hold = backend
        .faults()
        .hold_pass_of(PassOf::Reaper(ExpiryKind::Queue));
    let delayed = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move {
            backend
                .claim_expired(
                    ClaimId::generate(),
                    ExpiryKind::Queue,
                    1,
                    Duration::from_secs(30),
                )
                .await
        }
    });
    arrived(&hold, 1).await;

    let other = backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Dispatch,
            1,
            Duration::from_secs(30),
        )
        .await;

    assert_eq!(other.expect("the other kind passed").len(), 1);
    assert_eq!(hold.calls(), 1);
    assert!(!delayed.is_finished());
    hold.release();
    assert_eq!(delayed.await.expect("joined").expect("answered").len(), 1);
}

#[tokio::test]
async fn a_hold_set_on_one_sweeper_kind_holds_that_sweep_only_until_released() {
    let backend = Arc::new(faulty());
    let hold = backend
        .faults()
        .hold_pass_of(PassOf::Sweeper(SweepKind::Calls));
    let delayed = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move { backend.sweep(SweepKind::Calls, 10).await }
    });
    arrived(&hold, 1).await;

    let other = backend.sweep(SweepKind::Nodes, 10).await;

    assert_eq!(
        other.map_err(|error| error.to_string()),
        Err(NOT_SCRIPTED.to_owned())
    );
    assert!(!delayed.is_finished());
    hold.release();
    assert_eq!(
        delayed
            .await
            .expect("joined")
            .map_err(|error| error.to_string()),
        Err(NOT_SCRIPTED.to_owned())
    );
}

#[tokio::test]
async fn an_ack_the_wrapped_backend_refuses_records_no_time_even_after_a_claim_panicked() {
    let backend = Arc::new(faulty());
    backend.faults().panic_after_claim_of(ExpiryKind::Queue, 1);
    let panicked = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move {
            backend
                .claim_expired(
                    ClaimId::generate(),
                    ExpiryKind::Queue,
                    1,
                    Duration::from_secs(30),
                )
                .await
        }
    })
    .await;
    assert!(panicked.expect_err("the claim panicked").is_panic());

    let refused = backend
        .ack_expired(ExpiryKind::Queue, &ClaimId::generate(), &[])
        .await;

    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err("backend rejected the request as invalid: ack_expired is not scripted".to_owned())
    );
    assert_eq!(backend.faults().acked_at_of(ExpiryKind::Queue), None);
}

type Gated = FaultyBackend<FaultyBackend<RecordingBackend>>;

fn gated(start: i64) -> (Arc<Gated>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(Ts::try_from(start).expect("an instant")));
    let recording = RecordingBackend::new(Arc::clone(&clock)).accepting_acks();
    (
        Arc::new(FaultyBackend::new(FaultyBackend::new(recording))),
        clock,
    )
}

fn seconds(seconds: i64) -> Ts {
    Ts::try_from(seconds * 1_000_000).expect("an instant")
}

/// Moves the clock as a test that holds the Backend's time still does.
async fn step(backend: &Gated, clock: &ManualClock, by: Duration) {
    let _still = backend.faults().hold_clock_still().await;
    clock.advance(by).expect("the clock advances");
}

async fn panicking_claim(backend: &Arc<Gated>, kind: ExpiryKind) {
    backend.faults().panic_after_claim_of(kind, 1);
    let claim = tokio::spawn({
        let backend = Arc::clone(backend);
        async move {
            backend
                .claim_expired(ClaimId::generate(), kind, 1, Duration::from_secs(30))
                .await
        }
    });
    assert!(claim.await.expect_err("the claim panicked").is_panic());
}

/// Acknowledges the entry the first claim of the recording Backend took.
async fn ack(backend: &Gated, kind: ExpiryKind) -> Result<()> {
    backend
        .ack_expired(
            kind,
            &ClaimId::generate(),
            &[RecordingBackend::claimed_expiry(1).id().clone()],
        )
        .await
}

/// Polls `future` once, so that a step blocked behind the Backend's time is queued without being waited for;
/// what is left is the step that did not finish.
async fn polled_once<F: Future<Output = ()>>(mut future: Pin<Box<F>>) -> Option<Pin<Box<F>>> {
    poll_fn(|cx| match future.as_mut().poll(cx) {
        Poll::Ready(()) => Poll::Ready(None),
        Poll::Pending => Poll::Ready(Some(())),
    })
    .await
    .map(|()| future)
}

#[tokio::test]
async fn a_clock_step_between_the_claim_and_the_reading_of_its_time_does_not_move_the_recorded_claim_time()
 {
    let (backend, clock) = gated(7_000_000);
    backend.faults().panic_after_claim_of(ExpiryKind::Queue, 1);
    let at_claim = backend.inner().faults().hold_calls();
    let claim = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move {
            backend
                .claim_expired(
                    ClaimId::generate(),
                    ExpiryKind::Queue,
                    1,
                    Duration::from_secs(30),
                )
                .await
        }
    });
    arrived(&at_claim, 1).await;
    let at_reading = backend.inner().faults().hold_calls();
    at_claim.release();
    arrived(&at_reading, 1).await;

    let stepping = polled_once(Box::pin(step(&backend, &clock, Duration::from_secs(5)))).await;
    at_reading.release();
    assert!(claim.await.expect_err("the claim panicked").is_panic());
    if let Some(stepping) = stepping {
        stepping.await;
    }

    assert_eq!(
        backend.faults().claimed_at_of(ExpiryKind::Queue),
        Some(seconds(7))
    );
    assert_eq!(clock.now(), seconds(12));
}

#[tokio::test]
async fn a_clock_step_never_gets_ahead_of_a_claim_whose_time_is_not_yet_recorded() {
    let (backend, clock) = gated(7_000_000);
    backend.faults().panic_after_claim_of(ExpiryKind::Queue, 1);
    let at_claim = backend.inner().faults().hold_calls();
    let claim = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move {
            backend
                .claim_expired(
                    ClaimId::generate(),
                    ExpiryKind::Queue,
                    1,
                    Duration::from_secs(30),
                )
                .await
        }
    });
    arrived(&at_claim, 1).await;
    let at_reading = backend.inner().faults().hold_calls();
    at_claim.release();
    arrived(&at_reading, 1).await;
    let stepping = tokio::spawn({
        let backend = Arc::clone(&backend);
        let clock = Arc::clone(&clock);
        async move {
            let _still = backend.faults().hold_clock_still().await;
            clock
                .advance(Duration::from_secs(5))
                .expect("the clock advances");
            backend.faults().claimed_at_of(ExpiryKind::Queue)
        }
    });
    at_reading.release();
    assert!(claim.await.expect_err("the claim panicked").is_panic());

    assert_eq!(
        stepping.await.expect("joined"),
        Some(seconds(7)),
        "the step that ended after the claim took effect saw no claim time recorded"
    );
}

#[tokio::test]
async fn a_clock_step_between_an_acknowledgement_and_the_reading_of_its_time_does_not_move_the_recorded_ack_time()
 {
    let (backend, clock) = gated(7_000_000);
    panicking_claim(&backend, ExpiryKind::Queue).await;
    let at_ack = backend.inner().faults().hold_calls();
    let acknowledging = tokio::spawn({
        let backend = Arc::clone(&backend);
        async move { ack(&backend, ExpiryKind::Queue).await }
    });
    arrived(&at_ack, 1).await;
    let at_reading = backend.inner().faults().hold_calls();
    at_ack.release();
    arrived(&at_reading, 1).await;

    let stepping = polled_once(Box::pin(step(&backend, &clock, Duration::from_secs(5)))).await;
    at_reading.release();
    acknowledging
        .await
        .expect("joined")
        .expect("the ack succeeded");
    if let Some(stepping) = stepping {
        stepping.await;
    }

    assert_eq!(
        backend.faults().acked_at_of(ExpiryKind::Queue),
        Some(seconds(7))
    );
    assert_eq!(clock.now(), seconds(12));
}

#[tokio::test]
async fn a_successful_acknowledgement_after_a_claim_that_panicked_records_the_time_it_took_effect()
{
    let (backend, clock) = gated(7_000_000);
    panicking_claim(&backend, ExpiryKind::Queue).await;
    step(&backend, &clock, Duration::from_secs(5)).await;

    ack(&backend, ExpiryKind::Queue)
        .await
        .expect("the ack succeeded");

    assert_eq!(
        backend.faults().acked_at_of(ExpiryKind::Queue),
        Some(seconds(12))
    );
}

#[tokio::test]
async fn an_acknowledgement_before_any_claim_panicked_records_no_time_and_neither_does_one_of_another_kind()
 {
    let (backend, clock) = gated(7_000_000);
    ack(&backend, ExpiryKind::Queue)
        .await
        .expect("the ack succeeded");
    assert_eq!(backend.faults().acked_at_of(ExpiryKind::Queue), None);
    panicking_claim(&backend, ExpiryKind::Queue).await;
    step(&backend, &clock, Duration::from_secs(5)).await;

    ack(&backend, ExpiryKind::Dispatch)
        .await
        .expect("the ack succeeded");

    assert_eq!(backend.faults().acked_at_of(ExpiryKind::Dispatch), None);
    assert_eq!(backend.faults().acked_at_of(ExpiryKind::Queue), None);
}

#[tokio::test]
async fn only_the_first_acknowledgement_after_a_claim_that_panicked_is_timed() {
    let (backend, clock) = gated(7_000_000);
    panicking_claim(&backend, ExpiryKind::Queue).await;
    step(&backend, &clock, Duration::from_secs(5)).await;
    ack(&backend, ExpiryKind::Queue)
        .await
        .expect("the first ack succeeded");
    step(&backend, &clock, Duration::from_secs(8)).await;

    ack(&backend, ExpiryKind::Queue)
        .await
        .expect("the second ack succeeded");

    assert_eq!(
        backend.faults().acked_at_of(ExpiryKind::Queue),
        Some(seconds(12))
    );
}

#[tokio::test]
async fn an_acknowledgement_of_other_entries_after_a_claim_that_panicked_records_no_time_and_one_of_its_entries_does()
 {
    let (backend, clock) = gated(7_000_000);
    panicking_claim(&backend, ExpiryKind::Queue).await;
    step(&backend, &clock, Duration::from_secs(5)).await;
    let other = ExpiryId::try_from("another-entry".to_owned()).expect("an id");

    backend
        .ack_expired(ExpiryKind::Queue, &ClaimId::generate(), &[other])
        .await
        .expect("the ack succeeded");

    assert_eq!(backend.faults().acked_at_of(ExpiryKind::Queue), None);
    step(&backend, &clock, Duration::from_secs(8)).await;

    backend
        .ack_expired(
            ExpiryKind::Queue,
            &ClaimId::generate(),
            &[RecordingBackend::claimed_expiry(1).id().clone()],
        )
        .await
        .expect("the ack succeeded");

    assert_eq!(
        backend.faults().acked_at_of(ExpiryKind::Queue),
        Some(seconds(20))
    );
}
