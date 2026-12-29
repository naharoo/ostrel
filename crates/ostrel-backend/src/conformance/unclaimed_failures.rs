//! The failure of an attempt no responder has claimed: it applies once, to the call's current attempt, while the
//! call is in a state that has no attempt running or queued and Backend time is before the deadline.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_values::Ts;

use super::broadcast::{broadcast_call, broadcast_to};
use super::faulty_backend::FaultyBackend;
use super::retrying::{
    ONE_MICROSECOND, applied, branch_of, call_moved, call_of_moved, claimed_of, create, fail,
    leading_to, number, of_call, register_responder, retry_due_of, retrying_after, run_leased,
    standing,
};
use super::samples::{
    attempt_span_id, dispatch_to, earlier, group, later, new_call, redelivery_until,
};
use super::scenarios::{GROUP, call_outcome, record_of};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{
    CallState, CollectRule, DispatchSpec, ExpiryKind, NewCall, Next, Resolve, ResolveTarget,
    Transition,
};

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
            leading_to(
                call_moved(CallState::Admitted, CallState::Backoff, None),
                retrying_after(OutcomeCode::NoResponders, 2, first_retry)
            ),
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

pub async fn f331_a_failure_of_an_unclaimed_attempt_that_backs_off_is_stale_until_the_retry_is_due<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let first_retry = later(conformance_start(), BACKOFF);
    let second_retry = later(first_retry, BACKOFF);
    for before_due in [conformance_start(), earlier(first_retry, ONE_MICROSECOND)] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = admitted(backend).await?;
        backend
            .resolve(unclaimed_failure(
                call.call_id,
                1,
                OutcomeCode::NoResponders,
                Next::RetryAt(first_retry),
            ))
            .await?;
        fixture.clock().set(before_due)?;
        let before = record_of(backend, &call.call_id).await?;
        for next in [Next::Final, Next::RetryAt(second_retry)] {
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
                "a failure at {before_due:?} of the retry due at {first_retry:?} is stale"
            );
        }
        assert_eq!(
            record_of(backend, &call.call_id).await?,
            before,
            "the call is untouched"
        );
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let backed_off = eu_backed_off(&fixture).await?;
    let id = backed_off.call.call_id;
    let before = record_of(backend, &id).await?;
    for next in [
        Next::Final,
        Next::RetryAt(later(backed_off.retry_at, BACKOFF)),
    ] {
        assert_eq!(
            backend.resolve(branch_failure(id, "eu", 2, next)).await?,
            Transition::Stale,
            "a failure of a branch that backs off for a retry due at {:?} is stale before then",
            backed_off.retry_at
        );
    }
    assert_eq!(
        record_of(backend, &id).await?,
        before,
        "the call is untouched"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    backend
        .resolve(unclaimed_failure(
            call.call_id,
            1,
            OutcomeCode::NoResponders,
            Next::RetryAt(first_retry),
        ))
        .await?;
    fixture.clock().set(first_retry)?;
    let at_due = backend
        .resolve(unclaimed_failure(
            call.call_id,
            2,
            OutcomeCode::NoResponders,
            Next::RetryAt(second_retry),
        ))
        .await?;
    assert!(
        matches!(at_due, Transition::Applied(_)),
        "a failure at the instant the retry is due applies, got {at_due:?}"
    );
    assert_eq!(
        standing(&branch_of(backend, &call.call_id).await?),
        (CallState::Backoff, 3, 2, 0, None, None),
        "the second retry was counted"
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
        .set(earlier(call.deadline(), ONE_MICROSECOND))?;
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
        for at in [call.deadline(), later(call.deadline(), A_WHILE)] {
            let fixture = ConformanceFixture::new(factory).await?;
            let backend = fixture.backend();
            let call = admitted(backend).await?;
            if waiting {
                backend
                    .wait_one(
                        &call.call_id,
                        earlier(call.deadline(), Duration::from_secs(1)),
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
                    call.deadline()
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
    fixture.clock().set(retry_at)?;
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
        "the failure of the current attempt, once its retry is due, ends the call"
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
    backend.wait_one(&call.call_id, wait_until, None).await?;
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
            leading_to(
                call_moved(CallState::Waiting, CallState::Backoff, None),
                retrying_after(OutcomeCode::NoResponders, 2, later(wait_until, BACKOFF))
            ),
            Vec::new()
        ),
        "a failure once the wait has ended applies"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted(backend).await?;
    backend.wait_one(&call.call_id, wait_until, None).await?;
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

/// Both a final and a retried failure of `attempt` are stale and leave `call_id`'s record as it was.
async fn assert_failures_stale<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: CallId,
    attempt: u32,
    retry_at: Ts,
    why: &str,
) -> Result<(), ConformanceError> {
    let before = record_of(backend, &call_id).await?;
    for next in [Next::Final, Next::RetryAt(retry_at)] {
        assert_eq!(
            backend
                .resolve(unclaimed_failure(
                    call_id,
                    attempt,
                    OutcomeCode::NoResponders,
                    next
                ))
                .await?,
            Transition::Stale,
            "{why}"
        );
    }
    assert_eq!(
        record_of(backend, &call_id).await?,
        before,
        "the call is untouched: {why}"
    );
    Ok(())
}

pub async fn f198_a_failure_of_an_unclaimed_attempt_is_stale_for_a_call_in_any_other_state<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), BACKOFF);

    let fixture = ConformanceFixture::new(factory).await?;
    let running = run_leased(&fixture, new_call(&create(), conformance_start()), A_WHILE).await?;
    assert_failures_stale(
        fixture.backend(),
        running.call.call_id,
        1,
        retry_at,
        "attempt 1 of a running call was claimed, so it is no unclaimed attempt",
    )
    .await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let completed = admitted(backend).await?;
    backend
        .resolve(unclaimed_failure(
            completed.call_id,
            1,
            OutcomeCode::NoResponders,
            Next::Final,
        ))
        .await?;
    assert_failures_stale(
        backend,
        completed.call_id,
        1,
        retry_at,
        "a completed call is not failed again",
    )
    .await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let backing_off = admitted(backend).await?;
    backend
        .resolve(unclaimed_failure(
            backing_off.call_id,
            1,
            OutcomeCode::NoResponders,
            Next::RetryAt(retry_at),
        ))
        .await?;
    fixture.clock().set(backing_off.deadline())?;
    assert_failures_stale(
        backend,
        backing_off.call_id,
        2,
        later(backing_off.deadline(), BACKOFF),
        "a failure of the attempt a call backs off for, at its deadline, is left to the deadline handling",
    )
    .await?;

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
                    attempt: ostrel_gateway_proto::identifiers::AttemptNumber::FIRST,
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

pub async fn f203_an_undispatched_broadcast_backs_off_for_a_retry_that_dispatches_it_again<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    let id = call.call_id;
    let first_retry = later(conformance_start(), BACKOFF);
    let second_retry = later(first_retry, BACKOFF);

    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                id,
                1,
                OutcomeCode::NoResponders,
                Next::RetryAt(first_retry)
            ))
            .await?,
        applied(
            leading_to(
                call_of_moved(
                    call.op.clone(),
                    conformance_start(),
                    CallState::Admitted,
                    CallState::Backoff,
                    None
                ),
                retrying_after(OutcomeCode::NoResponders, 2, first_retry)
            ),
            Vec::new()
        ),
        "a Broadcast no group could take backs off like a unicast call"
    );
    assert_eq!(
        standing(&branch_of(backend, &id).await?),
        (CallState::Backoff, 2, 1, 0, None, None),
        "its own attempt and retries are counted, for the retry rule to read"
    );
    assert_eq!(
        backend
            .resolve(unclaimed_failure(
                id,
                1,
                OutcomeCode::NoResponders,
                Next::RetryAt(second_retry)
            ))
            .await?,
        Transition::Stale,
        "the same failure decided by a party that read the call before is stale"
    );

    fixture.clock().set(first_retry)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        retry_due_of(id),
        "its retry is due as the failure set it"
    );
    let Transition::Applied(moved) = backend
        .dispatch(
            &id,
            DispatchSpec {
                attempt: number(2),
                ..broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline())
            },
        )
        .await?
    else {
        return Err(ConformanceError::Setup {
            what: "the retry dispatches the Broadcast",
        });
    };
    assert_eq!(
        moved.call,
        call_of_moved(
            call.op.clone(),
            conformance_start(),
            CallState::Backoff,
            CallState::Queued,
            None
        )
    );
    assert_eq!(
        record_of(backend, &id)
            .await?
            .branches
            .iter()
            .map(|branch| (branch.branch.clone(), branch.current_attempt.get()))
            .collect::<Vec<_>>(),
        vec![
            (Branch::Group(group("eu")), 2),
            (Branch::Group(group("us")), 2)
        ],
        "the retry is the second attempt of every branch"
    );
    Ok(())
}

pub async fn f205_the_retries_a_broadcast_spent_finding_a_group_count_against_every_branch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    let id = call.call_id;
    let retry_at = later(conformance_start(), BACKOFF);
    backend
        .resolve(unclaimed_failure(
            id,
            1,
            OutcomeCode::NoResponders,
            Next::RetryAt(retry_at),
        ))
        .await?;
    fixture.clock().set(retry_at)?;

    let dispatched = backend
        .dispatch(
            &id,
            DispatchSpec {
                attempt: number(2),
                ..broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline())
            },
        )
        .await?;

    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "the retry dispatches the Broadcast: {dispatched:?}"
    );
    assert_eq!(
        record_of(backend, &id)
            .await?
            .branches
            .iter()
            .map(|branch| (
                branch.branch.clone(),
                branch.current_attempt.get(),
                branch.retries,
                branch.redeliveries
            ))
            .collect::<Vec<_>>(),
        vec![
            (Branch::Group(group("eu")), 2, 1, 0),
            (Branch::Group(group("us")), 2, 1, 0)
        ],
        "a branch starts its second attempt with the one retry its Broadcast spent, so the attempts of a branch stay within the policy's maximum"
    );
    Ok(())
}

/// A Broadcast of `eu` and `us` whose `eu` branch found no registration at its queue expiry and backs off for a
/// retry its second attempt waits for; the `us` branch is still queued.
struct BackedOff {
    call: NewCall,
    retry_at: Ts,
}

async fn eu_backed_off<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<BackedOff, ConformanceError> {
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    let queue_until = later(conformance_start(), BACKOFF);
    let retry_at = later(queue_until, BACKOFF);
    backend
        .dispatch(
            &call.call_id,
            broadcast_to(&["eu", "us"], Some(CollectRule::All), queue_until),
        )
        .await?;
    fixture.clock().set(queue_until)?;
    let expired = super::retrying::queue_expired(
        &ostrel_gateway_proto::identifiers::AttemptRef {
            call_id: call.call_id,
            branch: Branch::Group(group("eu")),
            attempt: number(1),
        },
        OutcomeCode::NoResponders,
        Next::RetryAt(retry_at),
    );
    assert!(matches!(
        backend.resolve(expired).await?,
        Transition::Applied(_)
    ));
    Ok(BackedOff { call, retry_at })
}

fn branch_failure(call_id: CallId, name: &str, attempt: u32, next: Next) -> Resolve {
    Resolve {
        reason: fail(OutcomeCode::NoResponders, ""),
        target: ResolveTarget::Branch {
            call_id,
            branch: Branch::Group(group(name)),
            attempt: number(attempt),
        },
        next,
    }
}

pub async fn f213_two_failures_of_one_unclaimed_attempt_of_a_branch_apply_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let backed_off = eu_backed_off(&fixture).await?;
    let id = backed_off.call.call_id;
    let next_retry = later(backed_off.retry_at, BACKOFF);
    fixture.clock().set(backed_off.retry_at)?;

    assert!(
        matches!(
            backend
                .resolve(branch_failure(id, "eu", 2, Next::RetryAt(next_retry)))
                .await?,
            Transition::Applied(_)
        ),
        "the failure of the second attempt of the branch backs it off again"
    );
    assert_eq!(
        backend
            .resolve(branch_failure(id, "eu", 2, Next::Final))
            .await?,
        Transition::Stale,
        "the same failure decided on a read from before is stale: it would end the branch the first one backed off"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let backed_off = eu_backed_off(&fixture).await?;
    let before = record_of(backend, &backed_off.call.call_id).await?;
    for attempt in [1, 3] {
        assert_eq!(
            backend
                .resolve(branch_failure(
                    backed_off.call.call_id,
                    "eu",
                    attempt,
                    Next::Final
                ))
                .await?,
            Transition::Stale,
            "attempt {attempt} is not the one the branch backs off for"
        );
    }
    assert_eq!(record_of(backend, &backed_off.call.call_id).await?, before);
    Ok(())
}

pub async fn f214_a_failure_of_a_branch_with_a_queued_or_claimed_attempt_is_stale<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let backed_off = eu_backed_off(&fixture).await?;
    let id = backed_off.call.call_id;
    let before = record_of(backend, &id).await?;
    assert_eq!(
        backend
            .resolve(branch_failure(id, "us", 1, Next::Final))
            .await?,
        Transition::Stale,
        "the attempt of the `us` branch is queued, and a pre-claim failure is not its end"
    );
    assert_eq!(record_of(backend, &id).await?, before);

    fixture.clock().set(backed_off.retry_at)?;
    let retried = backend
        .dispatch(
            &id,
            DispatchSpec {
                target: crate::types::Target::Group {
                    span_id: attempt_span_id(),
                    branch: Branch::Group(group("eu")),
                    group: group("eu"),
                },
                attempt: number(2),
                ..dispatch_to(&group("eu"), backed_off.call.deadline())
            },
        )
        .await?;
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    let before = record_of(backend, &id).await?;
    assert_eq!(
        backend
            .resolve(branch_failure(id, "eu", 2, Next::Final))
            .await?,
        Transition::Stale,
        "the retry of the `eu` branch was dispatched meanwhile, so a failure decided before it is stale"
    );
    assert_eq!(record_of(backend, &id).await?, before);
    Ok(())
}

pub async fn f215_a_failure_of_a_branch_at_or_after_the_deadline_is_stale<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for past in [Duration::ZERO, ONE_MICROSECOND] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let backed_off = eu_backed_off(&fixture).await?;
        let id = backed_off.call.call_id;
        let before = record_of(backend, &id).await?;
        fixture
            .clock()
            .set(later(backed_off.call.deadline(), past))?;
        assert_eq!(
            backend
                .resolve(branch_failure(id, "eu", 2, Next::Final))
                .await?,
            Transition::Stale,
            "the deadline handling decides at or after the deadline ({past:?} past it)"
        );
        assert_eq!(
            record_of(backend, &id).await?.branches,
            before.branches,
            "the branch is unchanged"
        );
    }
    Ok(())
}

fn queued_groups(record: crate::types::CallRecord) -> Vec<(CallState, Option<GroupName>)> {
    record
        .branches
        .into_iter()
        .map(|branch| (branch.state, branch.queued_group))
        .collect()
}

pub async fn f216_a_branch_names_the_group_whose_queue_holds_its_invocation_until_it_is_claimed_or_expires<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    use super::samples::{claim_request, registration, session};
    use ostrel_values::NodeId;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();

    let admitted_call = admitted(backend).await?;
    assert_eq!(
        queued_groups(record_of(backend, &admitted_call.call_id).await?),
        vec![(CallState::Admitted, None)],
        "an admitted call is in no queue"
    );
    backend
        .dispatch(
            &admitted_call.call_id,
            dispatch_to(&group("eu"), admitted_call.deadline()),
        )
        .await?;
    assert_eq!(
        queued_groups(record_of(backend, &admitted_call.call_id).await?),
        vec![(CallState::Queued, Some(group("eu")))],
        "a unicast invocation names the group whose queue it waits in"
    );

    let responder = registration(
        &session("eu-session"),
        NodeId::generate(),
        &group("eu"),
        std::slice::from_ref(&admitted_call.op),
    );
    backend.register(responder.clone()).await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-1", 1))
        .await?;
    assert_eq!(
        claimed.invocations.len(),
        1,
        "the responder of eu takes the invocation"
    );
    assert_eq!(
        queued_groups(record_of(backend, &admitted_call.call_id).await?),
        vec![(CallState::Running, None)],
        "a claimed invocation waits in no queue"
    );

    a_retry_names_the_group_it_is_dispatched_to(&fixture).await?;
    a_redelivery_names_the_group_of_the_attempt_that_was_lost(&fixture).await?;
    an_invocation_of_the_unassigned_queue_names_no_group(&fixture).await
}

async fn a_retry_names_the_group_it_is_dispatched_to<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let expiring = admitted(backend).await?;
    let expiry = later(conformance_start(), BACKOFF);
    backend
        .dispatch(&expiring.call_id, dispatch_to(&group("eu"), expiry))
        .await?;
    fixture.clock().set(expiry)?;
    let attempt = super::samples::unicast_attempt(expiring.call_id, 1);
    let retry_at = later(expiry, BACKOFF);
    assert!(
        matches!(
            backend
                .resolve(super::retrying::queue_expired(
                    &attempt,
                    OutcomeCode::NoResponders,
                    Next::RetryAt(retry_at),
                ))
                .await?,
            Transition::Applied(_)
        ),
        "the queue expiry ends the attempt"
    );
    assert_eq!(
        queued_groups(record_of(backend, &expiring.call_id).await?),
        vec![(CallState::Backoff, None)],
        "an invocation whose queue expiry ended it waits in no queue while the call backs off"
    );
    fixture.clock().set(retry_at)?;
    backend
        .dispatch(
            &expiring.call_id,
            DispatchSpec {
                attempt: number(2),
                ..dispatch_to(&group("us"), expiring.deadline())
            },
        )
        .await?;
    assert_eq!(
        queued_groups(record_of(backend, &expiring.call_id).await?),
        vec![(CallState::Queued, Some(group("us")))],
        "the retry's invocation names the group it was dispatched to, not the first attempt's"
    );

    Ok(())
}

async fn a_redelivery_names_the_group_of_the_attempt_that_was_lost<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let mut durable = new_call(&create(), conformance_start());
    if let Some(policy) = durable.record.policy.as_mut() {
        policy.delivery = Delivery::AtLeastOnce.into();
    }
    let running = super::scenarios::run(fixture, durable).await?;
    assert_eq!(
        queued_groups(record_of(backend, &running.call_id()).await?),
        vec![(CallState::Running, None)],
        "the claimed attempt waits in no queue"
    );

    backend
        .complete(
            &running.attempt(),
            super::scenarios::app_error(true),
            redelivery_until(running.call.deadline()),
        )
        .await?;

    assert_eq!(
        queued_groups(record_of(backend, &running.call_id()).await?),
        vec![(CallState::Queued, Some(group(GROUP)))],
        "a redelivered invocation waits in the queue of the group the lost attempt ran in"
    );
    Ok(())
}

async fn an_invocation_of_the_unassigned_queue_names_no_group<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let mut unassigned = new_call(&create(), conformance_start());
    if let Some(policy) = unassigned.record.policy.as_mut() {
        policy.delivery = Delivery::AtLeastOnce.into();
    }
    backend.admit(unassigned.clone()).await?;
    backend
        .dispatch(
            &unassigned.call_id,
            DispatchSpec {
                target: crate::types::Target::Unassigned {
                    span_id: attempt_span_id(),
                    allowed_groups: Some(vec![group("eu"), group("us")]),
                },
                ..dispatch_to(&group("eu"), unassigned.deadline())
            },
        )
        .await?;
    assert_eq!(
        queued_groups(record_of(backend, &unassigned.call_id).await?),
        vec![(CallState::Queued, None)],
        "an invocation of the unassigned queue waits in no group's queue"
    );
    Ok(())
}
