use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    CallState, ClaimId, DispatchSpec, GroupInfo, Invocation, LocalClaim, NotClaimed, Registration,
    RevisionNumber, SessionId, SpanId, Target,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use ostrel_values::Ts;
use tokio::sync::mpsc;

use super::super::mod_test::{Fixture, dispatchable, dispatcher, first, fixture, group};
use crate::dispatch::{DispatchError, Dispatched, Dispatcher, PreClaimOutcome};
use crate::local_seats::{Enrolment, LocalDelivery, LocalSeats, SeatTerms, UnpromisedCredits};

/// The credits a seat of these tests claims with, which no test spends.
const MORE_THAN_ANY_TEST_CLAIMS: u32 = 1_000;
use crate::metrics::{BuildInfo, Metrics};
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::{CALL_TRACE_ID, asking_node, logging};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const LEASE: Duration = Duration::from_secs(30);
const SESSION: &str = "session-here";

fn named(name: &str) -> GroupName {
    name.parse().expect("the test group name is valid")
}

/// A group the node holds one registration with credits of.
fn held_here(name: &str) -> GroupInfo {
    GroupInfo {
        local_registrations: 1,
        local_credits: 4,
        ..group(name, 1, 4)
    }
}

/// A registration of this node in `eu` the Backend holds live, whose Session sits on the node.
struct Seated {
    seats: Arc<LocalSeats>,
    reg_id: RegId,
    sender: mpsc::Sender<LocalDelivery>,
    deliveries: mpsc::Receiver<LocalDelivery>,
    _enrolment: Enrolment,
}

async fn seated(fixture: &Fixture, group_name: &str, op: &str, live: bool) -> Seated {
    seated_with_room(fixture, group_name, op, live, 4).await
}

async fn seated_with_room(
    fixture: &Fixture,
    group_name: &str,
    op: &str,
    live: bool,
    room: usize,
) -> Seated {
    let reg_id = RegId::generate();
    let session_id = SessionId::try_from(SESSION).expect("the test session id is not empty");
    if live {
        fixture
            .backend
            .register(Registration {
                reg_id,
                client_id: "orders-app".to_owned(),
                session_id: session_id.clone(),
                node_id: asking_node(),
                group: named(group_name),
                ops: vec![op.parse().expect("the test op is valid")],
                capacity: 4,
                labels: std::collections::BTreeMap::new(),
                lease_ttl: Duration::from_secs(600),
                sdk: None,
            })
            .await
            .expect("the test registration is accepted");
    }
    fixture.backend.take_calls();
    let seats = LocalSeats::new();
    let (sender, deliveries) = mpsc::channel(room);
    let enrolment = seats.enrol(
        SeatTerms {
            reg_id,
            session_id,
            group: named(group_name),
            ops: vec![op.parse().expect("the test op is valid")],
            credits: UnpromisedCredits::granted(MORE_THAN_ANY_TEST_CLAIMS),
        },
        sender.clone(),
    );
    Seated {
        seats,
        reg_id,
        sender,
        deliveries,
        _enrolment: enrolment,
    }
}

fn locally<'a>(fixture: &'a Fixture, seats: &'a LocalSeats) -> Dispatcher<'a> {
    dispatcher(fixture, first()).dispatching_locally(seats, LEASE)
}

fn the_dispatch_spec(queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        prefer: None,
        target: Target::Group {
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: Branch::Unicast,
            group: named("eu"),
        },
        attempt: AttemptNumber::FIRST,
        queue_expires_at,
        avoid_session: None,
        collect: None,
    }
}

fn the_queue_expiry(fixture: &Fixture) -> Ts {
    Ts::try_from(fixture.admitted.admitted_at.unix_micros() + 5_000_000)
        .expect("the test instant is valid")
}

#[tokio::test]
async fn a_call_for_a_group_a_seat_serves_is_dispatched_and_claimed_in_one_step_and_handed_to_the_seat()
 {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let mut seat = seated(&fixture, "eu", CREATE, true).await;

    let dispatched = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(dispatched, Dispatched::Claimed { group: named("eu") });
    let calls = fixture.backend.take_calls();
    let [
        FakeCall::Members { .. },
        FakeCall::DispatchAndClaim {
            call_id,
            spec,
            claim,
        },
    ] = calls.as_slice()
    else {
        panic!("a Members read and one combined step were expected, got {calls:?}");
    };
    assert_eq!(*call_id, fixture.admitted.call_id);
    assert_eq!(*spec, the_dispatch_spec(the_queue_expiry(&fixture)));
    assert_eq!(
        *claim,
        LocalClaim {
            claim_id: claim.claim_id.clone(),
            reg_id: seat.reg_id,
            session_id: SessionId::try_from(SESSION).expect("the test session id is not empty"),
            node_id: asking_node(),
            lease_ttl: LEASE,
        }
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Running)
    );
    let delivery = seat
        .deliveries
        .try_recv()
        .expect("the claimed invocation reached the seat");
    assert_eq!(delivery.reg_id, seat.reg_id);
    assert_eq!(
        delivery.invocation.attempt_ref.call_id,
        fixture.admitted.call_id
    );
}

#[tokio::test]
async fn a_dispatcher_with_no_seat_for_the_group_dispatches_as_before() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "us", CREATE, true).await;

    let dispatched = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: named("eu"),
            queue_expires_at: the_queue_expiry(&fixture),
        }
    );
    assert!(
        matches!(
            fixture.backend.take_calls().as_slice(),
            [FakeCall::Members { .. }, FakeCall::Dispatch { .. }]
        ),
        "a seat of another group takes no combined step"
    );
}

#[tokio::test]
async fn a_seat_that_serves_another_op_takes_no_combined_step() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "eu", "acme.orders.v1.Orders/Cancel", true).await;

    let dispatched = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert!(
        matches!(dispatched, Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    assert!(
        matches!(
            fixture.backend.take_calls().as_slice(),
            [FakeCall::Members { .. }, FakeCall::Dispatch { .. }]
        ),
        "the seat's op is not the call's"
    );
}

#[tokio::test]
async fn a_call_is_queued_as_a_plain_dispatch_for_each_reason_the_combined_step_gives() {
    for because in [
        NotClaimed::CallNotAdmitted,
        NotClaimed::RegistrationNotLive,
        NotClaimed::NoCredits,
        NotClaimed::GroupAtLimit,
        NotClaimed::QueueExpired,
        NotClaimed::KeptFromTheRegistration,
        NotClaimed::OlderInvocationWaits,
    ] {
        let fixture = fixture(CREATE).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, vec![held_here("eu")]);
        let mut seat = seated(&fixture, "eu", CREATE, true).await;
        fixture.backend.script_claim_degrades([because]);

        let dispatched = locally(&fixture, &seat.seats)
            .dispatch(&dispatchable(&fixture))
            .await
            .expect("the call is dispatched");

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: named("eu"),
                queue_expires_at: the_queue_expiry(&fixture),
            },
            "{because:?}"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Queued),
            "{because:?}"
        );
        assert!(
            seat.deliveries.try_recv().is_err(),
            "nothing was delivered when {because:?}"
        );
    }
}

#[tokio::test]
async fn a_registration_the_backend_holds_no_longer_live_is_a_degrade_and_not_a_claim() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let mut seat = seated(&fixture, "eu", CREATE, false).await;

    let dispatched = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert!(
        matches!(dispatched, Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert!(seat.deliveries.try_recv().is_err());
}

#[tokio::test]
async fn a_combined_step_that_finds_the_call_stale_changes_nothing_and_is_stale() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let mut seat = seated(&fixture, "eu", CREATE, true).await;
    fixture.backend.script_dispatches([TransitionReply::Stale]);

    let dispatched = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("a stale dispatch is an answer");

    assert_eq!(dispatched, Dispatched::Stale);
    assert!(seat.deliveries.try_recv().is_err());
}

#[tokio::test]
async fn a_combined_step_the_backend_never_applied_is_a_backend_error_and_delivers_nothing() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let mut seat = seated(&fixture, "eu", CREATE, true).await;
    fixture.backend.fail(FailingMethod::DispatchAndClaim, 1);

    let error = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect_err("the Backend did not take the step");

    assert!(
        matches!(
            error,
            DispatchError::Backend(BackendError::NotExecuted { .. })
        ),
        "{error:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted)
    );
    assert!(seat.deliveries.try_recv().is_err());
}

#[tokio::test]
async fn a_group_advertising_no_credit_ends_the_attempt_overloaded_without_a_combined_step() {
    let fixture = fixture(CREATE).await;
    fixture.backend.set_members(
        &fixture.admitted.op,
        vec![GroupInfo {
            local_registrations: 1,
            ..group("eu", 1, 0)
        }],
    );
    let seat = seated(&fixture, "eu", CREATE, true).await;

    let dispatched = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::DispatchAndClaim { .. })),
        "no combined step was made for a group with no credit"
    );
}

fn metrics_of() -> Arc<Metrics> {
    Arc::new(Metrics::new(
        asking_node(),
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ))
}

fn series(exposition: &str, name: &str) -> Option<f64> {
    exposition
        .lines()
        .find(|line| {
            line.starts_with(&format!("{name}{{")) && line.contains(&format!("op=\"{CREATE}\""))
        })
        .map(|line| {
            line.rsplit_once(' ')
                .expect("a series ends in its value")
                .1
                .parse()
                .expect("the value is a number")
        })
}

#[tokio::test]
async fn a_call_claimed_in_the_combined_step_counts_as_a_local_dispatch_only() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "eu", CREATE, true).await;
    let metrics = metrics_of();

    locally(&fixture, &seat.seats)
        .counting_in(&metrics)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    let exposition = metrics.render();
    assert_eq!(
        series(&exposition, "ostrel_dispatch_local_total"),
        Some(1.0)
    );
    assert_eq!(
        series(&exposition, "ostrel_dispatch_remote_total"),
        Some(0.0)
    );
}

#[tokio::test]
async fn a_call_dispatched_again_by_a_reaper_or_a_retry_timer_is_claimed_for_a_seat_in_the_combined_step_as_a_first_dispatch_is()
 {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let mut seat = seated(&fixture, "eu", CREATE, true).await;
    let metrics = metrics_of();

    let dispatched = locally(&fixture, &seat.seats)
        .counting_in(&metrics)
        .redispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched again");

    assert_eq!(dispatched, Dispatched::Claimed { group: named("eu") });
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Running)
    );
    let delivery = seat
        .deliveries
        .try_recv()
        .expect("the claimed invocation reached the seat");
    assert_eq!(delivery.reg_id, seat.reg_id);
    let exposition = metrics.render();
    assert_eq!(
        series(&exposition, "ostrel_dispatch_local_total"),
        Some(1.0)
    );
    assert_eq!(
        series(&exposition, "ostrel_dispatch_remote_total"),
        Some(0.0)
    );
}

#[tokio::test]
async fn a_call_queued_for_a_claim_counts_as_a_remote_dispatch_only_whether_or_not_a_seat_was_tried()
 {
    let tried = {
        let fixture = fixture(CREATE).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, vec![held_here("eu")]);
        let seat = seated(&fixture, "eu", CREATE, true).await;
        fixture
            .backend
            .script_claim_degrades([NotClaimed::NoCredits]);
        let metrics = metrics_of();
        locally(&fixture, &seat.seats)
            .counting_in(&metrics)
            .dispatch(&dispatchable(&fixture))
            .await
            .expect("the call is dispatched");
        metrics.render()
    };
    let untried = {
        let fixture = fixture(CREATE).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);
        let metrics = metrics_of();
        dispatcher(&fixture, first())
            .counting_in(&metrics)
            .dispatch(&dispatchable(&fixture))
            .await
            .expect("the call is dispatched");
        metrics.render()
    };

    for exposition in [tried, untried] {
        assert_eq!(
            series(&exposition, "ostrel_dispatch_remote_total"),
            Some(1.0)
        );
        assert_eq!(
            series(&exposition, "ostrel_dispatch_local_total"),
            Some(0.0)
        );
    }
}

#[tokio::test]
async fn a_dispatch_that_queues_nothing_counts_as_neither() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 0)]);
    let metrics = metrics_of();

    let dispatched = dispatcher(&fixture, first())
        .counting_in(&metrics)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(dispatched, Dispatched::Failed(PreClaimOutcome::Overloaded));
    let exposition = metrics.render();
    assert_eq!(series(&exposition, "ostrel_dispatch_local_total"), None);
    assert_eq!(series(&exposition, "ostrel_dispatch_remote_total"), None);
}

fn an_invocation_of(call_id: CallId) -> Invocation {
    Invocation {
        forwarded_token: None,
        attempt_ref: AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        op: CREATE.parse().expect("the test op is valid"),
        revision: RevisionNumber::try_from(1).expect("revision one is valid"),
        exchange_pattern: ExchangePattern::RequestResponse,
        deadline: Ts::UNIX_EPOCH,
        idempotency_key: None,
        payload: Bytes::new(),
        metadata: Bytes::new(),
        forward: Bytes::new(),
        trace: TraceContext::default(),
        lease_expires_at: Ts::UNIX_EPOCH,
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline: None,
        attempt_span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
        encrypt_payloads: false,
    }
}

/// The seat holds one delivery its Session has not read, so its channel of one has no room.
fn fill_the_channel(seat: &Seated) -> CallId {
    let held = CallId::generate();
    seat.sender
        .try_send(LocalDelivery {
            reg_id: seat.reg_id,
            invocation: an_invocation_of(held),
            spent_from: UnpromisedCredits::granted(0),
        })
        .expect("the channel has room for one");
    held
}

async fn with_a_channel_that_is_full(fixture: &Fixture) -> (Seated, CallId) {
    let seat = seated_with_room(fixture, "eu", CREATE, true, 1).await;
    let held = fill_the_channel(&seat);
    (seat, held)
}

async fn the_call_is_queued_for_any_registration_to_claim(
    fixture: &Fixture,
    dispatched: Dispatched,
    reg_id: RegId,
) {
    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: named("eu"),
            queue_expires_at: the_queue_expiry(fixture),
        }
    );
    assert!(
        matches!(
            fixture.backend.take_calls().as_slice(),
            [FakeCall::Members { .. }, FakeCall::Dispatch { .. }]
        ),
        "no combined step was made for a seat that cannot take the call"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued),
        "no attempt was claimed that no Responder holds"
    );
    let claimed = fixture
        .backend
        .claim_invocations(
            LocalClaim {
                claim_id: ClaimId::generate(),
                reg_id,
                session_id: SessionId::try_from(SESSION).expect("the test session id is not empty"),
                node_id: asking_node(),
                lease_ttl: LEASE,
            }
            .as_request(),
        )
        .await
        .expect("the registration claims");
    let calls: Vec<CallId> = claimed
        .invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.call_id)
        .collect();
    assert_eq!(calls, vec![fixture.admitted.call_id]);
}

#[tokio::test]
async fn a_seat_whose_channel_is_full_takes_no_claim_and_the_call_is_queued_for_the_claim_path() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let (mut seat, held) = with_a_channel_that_is_full(&fixture).await;
    let metrics = metrics_of();

    let dispatched = locally(&fixture, &seat.seats)
        .counting_in(&metrics)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    the_call_is_queued_for_any_registration_to_claim(&fixture, dispatched, seat.reg_id).await;
    let exposition = metrics.render();
    assert_eq!(
        series(&exposition, "ostrel_dispatch_remote_total"),
        Some(1.0)
    );
    assert_eq!(
        series(&exposition, "ostrel_dispatch_local_total"),
        Some(0.0)
    );
    assert_eq!(
        seat.deliveries
            .try_recv()
            .map(|delivery| delivery.invocation.attempt_ref.call_id),
        Ok(held),
        "the channel holds only what was there before"
    );
    assert!(seat.deliveries.try_recv().is_err());
}

#[tokio::test]
async fn a_seat_whose_session_stopped_reading_takes_no_claim_and_the_call_is_queued_for_the_claim_path()
 {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "eu", CREATE, true).await;
    let Seated {
        seats,
        reg_id,
        deliveries,
        sender,
        _enrolment,
    } = seat;
    drop(deliveries);

    let dispatched = locally(&fixture, &seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    drop(sender);
    the_call_is_queued_for_any_registration_to_claim(&fixture, dispatched, reg_id).await;
}

#[tokio::test]
async fn a_seat_that_cannot_take_the_call_is_passed_over_for_the_next_seat_in_turn() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let one = seated_with_room(&fixture, "eu", CREATE, true, 1).await;
    let other = seated_with_room(&fixture, "eu", CREATE, true, 1).await;
    let (full, mut open) = if one.reg_id < other.reg_id {
        (one, other)
    } else {
        (other, one)
    };
    fill_the_channel(&full);
    let seats = LocalSeats::new();
    let terms = |reg_id| SeatTerms {
        reg_id,
        session_id: SessionId::try_from(SESSION).expect("the test session id is not empty"),
        group: named("eu"),
        ops: vec![CREATE.parse().expect("the test op is valid")],
        credits: UnpromisedCredits::granted(MORE_THAN_ANY_TEST_CLAIMS),
    };
    let _full = seats.enrol(terms(full.reg_id), full.sender.clone());
    let _open = seats.enrol(terms(open.reg_id), open.sender.clone());

    let dispatched = locally(&fixture, &seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(dispatched, Dispatched::Claimed { group: named("eu") });
    let delivery = open
        .deliveries
        .try_recv()
        .expect("the seat with room took the call");
    assert_eq!(delivery.reg_id, open.reg_id);
    assert_eq!(
        delivery.invocation.attempt_ref.call_id,
        fixture.admitted.call_id
    );
}

#[tokio::test]
async fn a_combined_step_whose_answer_was_lost_is_sent_again_and_the_claim_it_made_is_handed_to_the_seat()
 {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let mut seat = seated(&fixture, "eu", CREATE, true).await;
    fixture
        .backend
        .fail(FailingMethod::DispatchAndClaimAnswerLost, 1);
    let metrics = metrics_of();

    let dispatched = locally(&fixture, &seat.seats)
        .counting_in(&metrics)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the repeat of the step is answered");

    assert_eq!(dispatched, Dispatched::Claimed { group: named("eu") });
    let calls = fixture.backend.take_calls();
    let [
        FakeCall::Members { .. },
        FakeCall::DispatchAndClaim { claim: first, .. },
        FakeCall::DispatchAndClaim { claim: second, .. },
    ] = calls.as_slice()
    else {
        panic!("the step and its repeat were expected, got {calls:?}");
    };
    assert_eq!(first, second, "a repeat is the same claim");
    let delivery = seat
        .deliveries
        .try_recv()
        .expect("the claimed invocation reached the seat");
    assert_eq!(
        delivery.invocation.attempt_ref.call_id,
        fixture.admitted.call_id
    );
    assert!(seat.deliveries.try_recv().is_err(), "it was delivered once");
    assert_eq!(
        series(&metrics.render(), "ostrel_dispatch_local_total"),
        Some(1.0)
    );
}

#[tokio::test]
async fn a_combined_step_whose_answer_is_lost_every_time_is_sent_three_times_and_is_the_backends_error()
 {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "eu", CREATE, true).await;
    fixture
        .backend
        .fail(FailingMethod::DispatchAndClaimAnswerLost, 3);

    let error = locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect_err("no answer ever came");

    assert!(
        matches!(
            error,
            DispatchError::Backend(BackendError::Ambiguous { .. })
        ),
        "{error:?}"
    );
    let steps = fixture
        .backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::DispatchAndClaim { .. }))
        .count();
    assert_eq!(steps, 3);
}

#[tokio::test]
async fn a_combined_step_the_backend_never_applied_is_sent_once() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "eu", CREATE, true).await;
    fixture.backend.fail(FailingMethod::DispatchAndClaim, 1);

    locally(&fixture, &seat.seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect_err("the Backend did not take the step");

    let steps = fixture
        .backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::DispatchAndClaim { .. }))
        .count();
    assert_eq!(steps, 1);
}

#[tokio::test]
async fn a_seat_that_closes_as_the_claimed_invocation_is_handed_over_is_reported_in_the_trace_of_the_call()
 {
    let (logs, _guard) = logging();
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "eu", CREATE, true).await;
    let Seated {
        seats,
        deliveries,
        sender,
        _enrolment,
        ..
    } = seat;
    let gate = fixture.backend.hold_next_dispatch_and_claim();
    let call = dispatchable(&fixture);
    let on_this_node = locally(&fixture, &seats);

    let (outcome, ()) = tokio::join!(
        async {
            on_this_node
                .dispatch(&call)
                .await
                .expect("the call is dispatched")
        },
        async {
            gate.entered().await;
            drop(deliveries);
            gate.release();
        }
    );

    assert_eq!(outcome, Dispatched::Claimed { group: named("eu") });
    drop(sender);
    let lines = logs.lines_with("a claimed invocation was not handed to its seat");
    assert_eq!(lines.len(), 1, "{lines:?}");
    for expected in [
        format!("trace_id={CALL_TRACE_ID}"),
        format!("call_id={}", fixture.admitted.call_id),
    ] {
        assert!(
            lines[0].contains(&expected),
            "{expected} is not in {}",
            lines[0]
        );
    }
}
