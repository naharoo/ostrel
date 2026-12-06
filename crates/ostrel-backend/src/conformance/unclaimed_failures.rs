//! The failure of an attempt no responder has claimed: it applies once, to the call's current attempt, while the
//! call is in a state that has no attempt running or queued and Backend time is before the deadline.

use std::time::Duration;

use ostrel_proto::identifiers::{Branch, CallId};
use ostrel_proto::ostrel::gateway::v1::{Executed, OutcomeCode};

use super::faulty_backend::FaultyBackend;
use super::retrying::{
    ONE_MICROSECOND, applied, branch_of, call_moved, claimed_of, create, fail, number, of_call,
    register_responder, retry_due_of, run_leased, standing,
};
use super::samples::{dispatch_to, earlier, group, later, new_call};
use super::scenarios::{GROUP, call_outcome, record_of};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{CallState, ExpiryKind, NewCall, Next, Resolve, ResolveTarget, Transition};

const BACKOFF: Duration = Duration::from_secs(2);
const A_WHILE: Duration = Duration::from_secs(3600);

fn unclaimed_failure(call_id: CallId, attempt: u32, code: OutcomeCode, next: Next) -> Resolve {
    Resolve {
        reason: fail(code, ""),
        target: ResolveTarget::Unclaimed {
            call_id,
            attempt: number(attempt),
        },
        next,
    }
}

async fn admitted<B: Backend>(backend: &FaultyBackend<B>) -> Result<NewCall, ConformanceError> {
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    Ok(call)
}

pub async fn f191_two_failures_of_one_unclaimed_attempt_apply_once<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    let first_retry = later(conformance_start(), BACKOFF);
    let second_retry = later(first_retry, BACKOFF);

    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                call.call_id,
                1,
                OutcomeCode::NoResponders,
                Next::RetryAt(first_retry)
            ))
            .await?,
        applied(
            call_moved(CallState::Admitted, CallState::Backoff, None),
            Vec::new()
        ),
        "the first failure of attempt 1 sends the call to BACKOFF"
    );
    for (what, next) in [
        ("a second retry", Next::RetryAt(second_retry)),
        ("an end", Next::Final),
    ] {
        assert_eq!(
            backend
                .resolve(unclaimed_failure(
                    call.call_id,
                    1,
                    OutcomeCode::NoResponders,
                    next
                ))
                .await?,
            Transition::Stale,
            "{what} decided by a party that read the call before the first failure is stale"
        );
    }
    assert_eq!(
        standing(&branch_of(backend, &call.call_id).await?),
        (CallState::Backoff, 2, 1, 0, None, None),
        "one retry was counted and the call has no outcome"
    );
    fixture.clock().set(first_retry)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        retry_due_of(call.call_id),
        "the retry is still due at the time the first failure set"
    );
    Ok(())
}

pub async fn f192_a_failure_at_or_after_the_deadline_is_stale<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    fixture
        .clock()
        .set(earlier(call.deadline, ONE_MICROSECOND))?;
    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                call.call_id,
                1,
                OutcomeCode::NoResponders,
                Next::Final
            ))
            .await?,
        applied(
            call_moved(
                CallState::Admitted,
                CallState::Completed,
                Some(call_outcome(
                    call.call_id,
                    OutcomeCode::NoResponders,
                    Executed::No,
                    0
                ))
            ),
            Vec::new()
        ),
        "a failure just before the deadline ends the call"
    );

    for waiting in [false, true] {
        for at in [call.deadline, later(call.deadline, A_WHILE)] {
            let fixture = ConformanceFixture::new(factory).await?;
            let backend = fixture.backend();
            let call = admitted(backend).await?;
            if waiting {
                backend
                    .wait(
                        &call.call_id,
                        earlier(call.deadline, Duration::from_secs(1)),
                        None,
                    )
                    .await?;
            }
            fixture.clock().set(at)?;
            let before = record_of(backend, &call.call_id).await?;
            for next in [Next::Final, Next::RetryAt(later(at, BACKOFF))] {
                assert_eq!(
                    backend
                        .resolve(unclaimed_failure(
                            call.call_id,
                            1,
                            OutcomeCode::NoResponders,
                            next
                        ))
                        .await?,
                    Transition::Stale,
                    "a failure at {at:?} of a call (waiting: {waiting}) with its deadline at {:?} is left to the deadline handling",
                    call.deadline
                );
            }
            assert_eq!(
                record_of(backend, &call.call_id).await?,
                before,
                "the call is untouched"
            );
        }
    }
    Ok(())
}

pub async fn f193_a_failure_of_an_attempt_that_is_not_the_current_one_is_stale<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    let retry_at = later(conformance_start(), BACKOFF);
    backend
        .resolve(unclaimed_failure(
            call.call_id,
            1,
            OutcomeCode::NoResponders,
            Next::RetryAt(retry_at),
        ))
        .await?;
    let before = record_of(backend, &call.call_id).await?;

    for attempt in [1, 3] {
        for next in [Next::Final, Next::RetryAt(later(retry_at, BACKOFF))] {
            assert_eq!(
                backend
                    .resolve(unclaimed_failure(
                        call.call_id,
                        attempt,
                        OutcomeCode::NoResponders,
                        next
                    ))
                    .await?,
                Transition::Stale,
                "a failure of attempt {attempt} of a call whose current attempt is 2 is stale"
            );
        }
    }
    assert_eq!(
        record_of(backend, &call.call_id).await?,
        before,
        "the call is untouched"
    );
    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                call.call_id,
                2,
                OutcomeCode::NoResponders,
                Next::Final
            ))
            .await?,
        applied(
            call_moved(
                CallState::Backoff,
                CallState::Completed,
                Some(call_outcome(
                    call.call_id,
                    OutcomeCode::NoResponders,
                    Executed::No,
                    0
                ))
            ),
            Vec::new()
        ),
        "the failure of the current attempt ends the call"
    );
    Ok(())
}

pub async fn f194_a_failure_of_a_call_with_no_unclaimed_attempt_is_stale<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    register_responder(backend, "responder-session", &call).await?;
    backend.admit(call.clone()).await?;
    let queue_expires_at = later(conformance_start(), Duration::from_secs(5));
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), queue_expires_at))
        .await?;
    let before = record_of(backend, &call.call_id).await?;
    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                call.call_id,
                1,
                OutcomeCode::NoResponders,
                Next::Final
            ))
            .await?,
        Transition::Stale,
        "the attempt of a queued call is no unclaimed attempt: its queue expiry decides"
    );
    assert_eq!(record_of(backend, &call.call_id).await?, before);

    let admitted = admitted(backend).await?;
    let before = record_of(backend, &admitted.call_id).await?;
    assert_eq!(
        backend
            .resolve(of_call(
                fail(OutcomeCode::NoResponders, ""),
                admitted.call_id,
                Next::Final
            ))
            .await?,
        Transition::Stale,
        "a failure of the call as a whole does not end a call no attempt of which is running"
    );
    assert_eq!(record_of(backend, &admitted.call_id).await?, before);
    Ok(())
}

pub async fn f197_a_failure_of_a_waiting_call_is_stale_until_its_wait_has_ended<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let wait_until = later(conformance_start(), Duration::from_secs(10));
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    backend.wait(&call.call_id, wait_until, None).await?;
    let before = record_of(backend, &call.call_id).await?;

    for at in [conformance_start(), earlier(wait_until, ONE_MICROSECOND)] {
        fixture.clock().set(at)?;
        for next in [Next::Final, Next::RetryAt(later(wait_until, BACKOFF))] {
            assert_eq!(
                backend
                    .resolve(unclaimed_failure(
                        call.call_id,
                        1,
                        OutcomeCode::NoResponders,
                        next
                    ))
                    .await?,
                Transition::Stale,
                "a failure at {at:?} of a call that waits until {wait_until:?} would end its wait early"
            );
        }
        assert_eq!(
            record_of(backend, &call.call_id).await?,
            before,
            "the call still waits"
        );
    }

    fixture.clock().set(wait_until)?;
    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                call.call_id,
                1,
                OutcomeCode::NoResponders,
                Next::RetryAt(later(wait_until, BACKOFF))
            ))
            .await?,
        applied(
            call_moved(CallState::Waiting, CallState::Backoff, None),
            Vec::new()
        ),
        "a failure once the wait has ended applies"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    backend.wait(&call.call_id, wait_until, None).await?;
    fixture.clock().set(wait_until)?;
    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                call.call_id,
                1,
                OutcomeCode::NoResponders,
                Next::Final
            ))
            .await?,
        applied(
            call_moved(
                CallState::Waiting,
                CallState::Completed,
                Some(call_outcome(
                    call.call_id,
                    OutcomeCode::NoResponders,
                    Executed::No,
                    0
                ))
            ),
            Vec::new()
        ),
        "a failure once the wait has ended ends the call"
    );
    Ok(())
}

pub async fn f198_a_failure_of_an_unclaimed_attempt_is_stale_for_a_call_in_any_other_state<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run_leased(&fixture, new_call(&create(), conformance_start()), A_WHILE).await?;
    let before = record_of(backend, &running.call.call_id).await?;
    for next in [
        Next::Final,
        Next::RetryAt(later(conformance_start(), BACKOFF)),
    ] {
        assert_eq!(
            backend
                .resolve(unclaimed_failure(
                    running.call.call_id,
                    1,
                    OutcomeCode::NoResponders,
                    next
                ))
                .await?,
            Transition::Stale,
            "attempt 1 of a running call was claimed, so it is no unclaimed attempt"
        );
    }
    assert_eq!(
        record_of(backend, &running.call.call_id).await?,
        before,
        "the running call is untouched"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    backend
        .resolve(unclaimed_failure(
            call.call_id,
            1,
            OutcomeCode::NoResponders,
            Next::Final,
        ))
        .await?;
    let before = record_of(backend, &call.call_id).await?;
    for next in [
        Next::Final,
        Next::RetryAt(later(conformance_start(), BACKOFF)),
    ] {
        assert_eq!(
            backend
                .resolve(unclaimed_failure(
                    call.call_id,
                    1,
                    OutcomeCode::NoResponders,
                    next
                ))
                .await?,
            Transition::Stale,
            "a completed call is not failed again"
        );
    }
    assert_eq!(
        record_of(backend, &call.call_id).await?,
        before,
        "the completed call is untouched"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    let retry_at = later(conformance_start(), BACKOFF);
    backend
        .resolve(unclaimed_failure(
            call.call_id,
            1,
            OutcomeCode::NoResponders,
            Next::RetryAt(retry_at),
        ))
        .await?;
    fixture.clock().set(call.deadline)?;
    let before = record_of(backend, &call.call_id).await?;
    for next in [Next::Final, Next::RetryAt(later(call.deadline, BACKOFF))] {
        assert_eq!(
            backend
                .resolve(unclaimed_failure(
                    call.call_id,
                    2,
                    OutcomeCode::NoResponders,
                    next
                ))
                .await?,
            Transition::Stale,
            "a failure of the attempt a call backs off for, at its deadline, is left to the deadline handling"
        );
    }
    assert_eq!(
        record_of(backend, &call.call_id).await?,
        before,
        "the backing off call is untouched"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    let before = record_of(backend, &call.call_id).await?;
    assert_eq!(
        backend
            .resolve(Resolve {
                reason: fail(OutcomeCode::NoResponders, ""),
                target: ResolveTarget::Branch {
                    call_id: call.call_id,
                    branch: Branch::Unicast,
                },
                next: Next::Final,
            })
            .await?,
        Transition::Stale,
        "a failure of the unicast branch of a call with no live attempt is stale"
    );
    assert_eq!(record_of(backend, &call.call_id).await?, before);
    Ok(())
}
