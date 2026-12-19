use std::sync::Arc;

use ostrel_backend::ManualClock;
use ostrel_backend::types::Next;
use ostrel_backend::types::{Resolve, ResolveReason, ResolveTarget};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_values::Ts;

use super::*;
use crate::responders::mod_test::{Running, fixture_reading, running_on};
use crate::test_backend::FailingMethod;
use crate::test_support::{auto_local_clock, backend_clock};

async fn running() -> (Running, Arc<ManualClock>) {
    let backend_time = backend_clock();
    let fixture = fixture_reading(Arc::clone(&backend_time), auto_local_clock() as Arc<_>).await;
    (running_on(fixture).await, backend_time)
}

fn lease_of(running: &Running) -> Ts {
    running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .expect("the attempt is claimed")
        .lease_expires_at
}

fn before(instant: Ts, micros: i64) -> Ts {
    Ts::try_from(instant.unix_micros() - micros).expect("an instant")
}

#[tokio::test]
async fn a_claimed_attempt_within_its_lease_is_live() {
    let (running, _clock) = running().await;

    assert!(attempt_is_live(&running.fixture.backend, &running.attempt).await);
}

#[tokio::test]
async fn an_attempt_is_live_up_to_the_instant_before_its_lease_runs_out_and_not_at_it() {
    let (running, clock) = running().await;
    let lease = lease_of(&running);

    clock
        .set(before(lease, 1))
        .expect("the clock moves forward");
    let one_before = attempt_is_live(&running.fixture.backend, &running.attempt).await;
    clock.set(lease).expect("the clock moves forward");
    let at_it = attempt_is_live(&running.fixture.backend, &running.attempt).await;

    assert_eq!((one_before, at_it), (true, false));
}

#[tokio::test]
async fn an_attempt_the_backend_ended_is_not_live_though_its_lease_has_not_run_out() {
    let (running, _clock) = running().await;
    running
        .fixture
        .backend
        .resolve(Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::Internal.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Attempt(running.attempt.clone()),
            next: Next::Final,
        })
        .await
        .expect("the Backend ends the attempt");

    assert!(!attempt_is_live(&running.fixture.backend, &running.attempt).await);
}

#[tokio::test]
async fn an_attempt_number_the_call_never_made_is_not_live() {
    let (running, _clock) = running().await;
    let other = AttemptRef {
        attempt: AttemptNumber::try_from(2).expect("an attempt number"),
        ..running.attempt.clone()
    };

    assert!(!attempt_is_live(&running.fixture.backend, &other).await);
}

#[tokio::test]
async fn a_branch_the_call_never_had_is_not_live() {
    let (running, _clock) = running().await;
    let other = AttemptRef {
        branch: Branch::Group("us".parse().expect("a group")),
        ..running.attempt.clone()
    };

    assert!(!attempt_is_live(&running.fixture.backend, &other).await);
}

#[tokio::test]
async fn a_call_the_backend_does_not_hold_has_no_live_attempt() {
    let (running, _clock) = running().await;
    let other = AttemptRef {
        call_id: CallId::generate(),
        ..running.attempt.clone()
    };

    assert!(!attempt_is_live(&running.fixture.backend, &other).await);
}

#[tokio::test]
async fn a_backend_that_cannot_read_the_call_confirms_nothing() {
    let (running, _clock) = running().await;
    running.fixture.backend.fail(FailingMethod::Call, 1);

    assert!(!attempt_is_live(&running.fixture.backend, &running.attempt).await);
}

#[tokio::test]
async fn a_backend_that_cannot_tell_its_time_confirms_nothing() {
    let (running, _clock) = running().await;
    running.fixture.backend.fail(FailingMethod::Now, 1);

    assert!(!attempt_is_live(&running.fixture.backend, &running.attempt).await);
}
