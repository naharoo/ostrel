use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_backend::types::{
    CallState, DispatchSpec, ExpiryId, ExpiryKind, ExpirySubject, Next, Resolve, ResolveReason,
    ResolveTarget, Target,
};
use ostrel_proto::identifiers::{AttemptNumber, Ts};
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::super::mod_test::{
    Fixture, dispatchable, dispatcher, first, fixture_with_clocks, group, housekeeping,
};
use super::super::{Dispatched, PreClaimOutcome};
use crate::test_backend::FakeCall;
use crate::test_support::{backend_clock, local_clock};

const PATIENT: &str = "acme.orders.v1.Orders/Patient";
const PATIENT_DURABLE: &str = "acme.orders.v1.Orders/PatientDurable";
const WAIT: Duration = Duration::from_secs(5);

async fn patient(op: &str) -> (Fixture, Arc<ManualClock>) {
    let backend_time = backend_clock();
    let fixture = fixture_with_clocks(op, local_clock(), Arc::clone(&backend_time)).await;
    (fixture, backend_time)
}

fn after(at: Ts, by: Duration) -> Ts {
    Ts::try_from(at.unix_micros() + i64::try_from(by.as_micros()).expect("a small duration"))
        .expect("the test instant is valid")
}

fn wait_until(fixture: &Fixture) -> Ts {
    after(fixture.admitted.admitted_at, WAIT)
}

fn recheck_after(fixture: &Fixture, until: Ts) -> Ts {
    let now = Ts::try_from(fixture.backend.now_micros()).expect("the test instant is valid");
    until.min(after(
        now,
        housekeeping().wait_recheck_interval.as_duration(),
    ))
}

fn wait_entry(fixture: &Fixture) -> Option<(ExpiryId, Ts)> {
    fixture.backend.expiry_entry(
        ExpiryKind::Wait,
        &ExpirySubject::Call(fixture.admitted.call_id),
    )
}

async fn waiting(fixture: &Fixture) -> Dispatched {
    fixture
        .backend
        .set_members(&fixture.admitted.op, Vec::new());
    dispatcher(fixture, first())
        .dispatch(&dispatchable(fixture))
        .await
        .expect("the call waits")
}

#[tokio::test]
async fn an_at_most_once_call_with_no_usable_group_waits_until_the_end_of_its_wait() {
    let (fixture, _) = patient(PATIENT).await;
    let until = wait_until(&fixture);

    let dispatched = waiting(&fixture).await;

    assert_eq!(dispatched, Dispatched::Waiting { until });
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Members {
                op: fixture.admitted.op.clone()
            },
            FakeCall::Call {
                call_id: fixture.admitted.call_id
            },
            FakeCall::Wait {
                call_id: fixture.admitted.call_id,
                until,
                recheck_at: Some(recheck_after(&fixture, until)),
            },
        ]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
}

#[tokio::test]
async fn an_at_least_once_call_with_no_usable_group_is_queued_for_any_group_until_the_end_of_its_wait()
 {
    let (fixture, _) = patient(PATIENT_DURABLE).await;
    let until = wait_until(&fixture);

    let dispatched = waiting(&fixture).await;

    assert_eq!(
        dispatched,
        Dispatched::QueuedUnassigned {
            queue_expires_at: until
        }
    );
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Dispatch {
            call_id: fixture.admitted.call_id,
            spec: DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: None
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: until,
                avoid_session: None,
                collect: None,
            },
        })
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_wait_that_a_group_ends_dispatches_the_call_and_removes_the_wait() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);

    let dispatched = dispatcher(&fixture, first())
        .wait_due(&entry, fixture.admitted.call_id)
        .await
        .expect("the waiting call is dispatched");

    assert!(
        matches!(dispatched, Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert_eq!(wait_entry(&fixture), None);
}

#[tokio::test]
async fn a_wait_that_is_not_over_and_finds_no_group_is_rescheduled() {
    let (fixture, backend_time) = patient(PATIENT).await;
    let until = wait_until(&fixture);
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.advance(Duration::from_secs(2)).unwrap();
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(&entry, fixture.admitted.call_id)
        .await
        .expect("the wait is rescheduled");

    assert_eq!(dispatched, Dispatched::Waiting { until });
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Wait {
            call_id: fixture.admitted.call_id,
            until,
            recheck_at: Some(recheck_after(&fixture, until)),
        })
    );
}

#[tokio::test]
async fn a_wait_that_is_over_ends_the_call_no_responders_and_not_before() {
    let (fixture, backend_time) = patient(PATIENT).await;
    let until = wait_until(&fixture);
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time
        .advance(WAIT.saturating_sub(Duration::from_micros(1)))
        .unwrap();
    let before = dispatcher(&fixture, first())
        .wait_due(&entry, fixture.admitted.call_id)
        .await
        .expect("the wait is rescheduled");
    assert_eq!(before, Dispatched::Waiting { until });
    backend_time.advance(Duration::from_micros(1)).unwrap();
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(&entry, fixture.admitted.call_id)
        .await
        .expect("the wait ends");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Resolve(Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(fixture.admitted.call_id),
            next: Next::Final,
        }))
    );
    assert_eq!(
        fixture
            .backend
            .outcome_of(&fixture.admitted.call_id)
            .map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::NoResponders))
    );
}

#[tokio::test]
async fn a_wait_entry_of_a_call_that_moved_on_is_acknowledged_and_changes_nothing() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);
    let racer = dispatcher(&fixture, first());
    racer
        .wait_due(&entry, fixture.admitted.call_id)
        .await
        .expect("the first racer dispatches");
    fixture.backend.take_calls();

    let second = racer
        .wait_due(&entry, fixture.admitted.call_id)
        .await
        .expect("the second racer finds the call moved on");

    assert_eq!(second, Dispatched::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_wait_entry_that_comes_due_at_the_deadline_is_left_to_the_deadline() {
    let (fixture, backend_time) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.set(fixture.admitted.deadline).unwrap();
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(&entry, fixture.admitted.call_id)
        .await
        .expect("the deadline decides");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
}

#[tokio::test]
async fn a_registration_for_an_op_dispatches_the_calls_waiting_for_it() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the waiting calls are dispatched");

    assert_eq!(dispatched.len(), 1);
    assert!(
        matches!(dispatched[0], Dispatched::Queued { .. }),
        "{dispatched:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_registration_for_an_op_with_no_waiting_call_dispatches_nothing() {
    let (fixture, _) = patient(PATIENT).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("nothing waits");

    assert_eq!(dispatched, Vec::new());
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted)
    );
}
