use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallState, DispatchSpec, GroupInfo, LocalClaim, NotClaimed, Registration, SessionId, SpanId,
    Target,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::{AttemptNumber, Branch, GroupName, RegId, Ts};
use tokio::sync::mpsc;

use super::super::mod_test::{Fixture, dispatchable, dispatcher, first, fixture, group};
use crate::dispatch::{DispatchError, Dispatched, Dispatcher, PreClaimOutcome};
use crate::local_seats::{Enrolment, LocalDelivery, LocalSeats, SeatTerms};
use crate::metrics::{BuildInfo, Metrics};
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::asking_node;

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
    deliveries: mpsc::Receiver<LocalDelivery>,
    _enrolment: Enrolment,
}

async fn seated(fixture: &Fixture, group_name: &str, op: &str, live: bool) -> Seated {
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
    let (sender, deliveries) = mpsc::channel(4);
    let enrolment = seats.enrol(
        SeatTerms {
            reg_id,
            session_id,
            group: named(group_name),
            ops: vec![op.parse().expect("the test op is valid")],
        },
        sender,
    );
    Seated {
        seats,
        reg_id,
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
async fn a_claimed_call_whose_seat_is_gone_is_still_the_claimed_attempt_of_the_backend() {
    let fixture = fixture(CREATE).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![held_here("eu")]);
    let seat = seated(&fixture, "eu", CREATE, true).await;
    let Seated {
        seats, deliveries, ..
    } = seat;
    drop(deliveries);

    let dispatched = locally(&fixture, &seats)
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

    assert_eq!(dispatched, Dispatched::Claimed { group: named("eu") });
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Running),
        "the attempt is the Backend's: its lease redelivers it"
    );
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
    assert_eq!(series(&exposition, "ostrel_dispatch_remote_total"), None);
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
        assert_eq!(series(&exposition, "ostrel_dispatch_local_total"), None);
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
