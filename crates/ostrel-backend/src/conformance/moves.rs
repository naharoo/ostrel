use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::retrying::{attempt_of_moved, call_of_moved, of_unclaimed};
use super::samples::{later, new_call, op};
use super::scenarios::{
    GROUP, attempt_outcome, call_outcome, call_with_stop_grace, call_with_timers, decided,
    ok_result, queue, record_of, run, with_detail_code,
};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{
    Admission, AttemptMove, AttemptPhase, AttemptResult, CallMove, CallSelector, CallState,
    CancelRequest, CancelResult, Completion, Made, Moved, Next, Resolve, ResolveReason,
    ResolveTarget, Transition,
};

const STOP_GRACE: Duration = Duration::from_secs(5);
const REASON: &str = "caller gave up";

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: REASON.to_owned(),
        by: "client-a".to_owned(),
    }
}

fn by_id(call_id: CallId) -> CallSelector {
    CallSelector::CallId(call_id)
}

fn of_attempt(reason: ResolveReason, attempt: &AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    }
}

fn of_call(reason: ResolveReason, call_id: CallId, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Call(call_id),
        next,
    }
}

/// A call that changed state from `left` to `entered`, ending with `outcome` when `entered` is terminal.
fn call_moved(left: CallState, entered: CallState, outcome: Option<Outcome>) -> CallMove {
    call_of_moved(create(), conformance_start(), left, entered, outcome)
}

fn attempt_moved(
    attempt: &AttemptRef,
    left: AttemptPhase,
    entered: AttemptPhase,
    outcome: Option<Outcome>,
) -> AttemptMove {
    attempt_of_moved(create(), attempt, left, entered, outcome)
}

fn made_new(call: CallMove, attempts: Vec<AttemptMove>) -> Moved {
    Moved {
        made: Made::New,
        call,
        attempts,
    }
}

/// What a replay reports: nothing moved, so every state it names is the one the call and its attempts are in.
fn made_again(
    call_state: CallState,
    outcome: Option<Outcome>,
    attempts: Vec<AttemptMove>,
) -> Moved {
    Moved {
        made: Made::Replay,
        call: call_moved(call_state, call_state, outcome),
        attempts,
    }
}

pub async fn f132_admit_says_whether_it_made_the_call_or_replayed_its_admission<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());

    assert_eq!(
        backend.admit(call.clone()).await?,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New
        },
        "the first admit made the call"
    );
    assert_eq!(
        backend.admit(call.clone()).await?,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::Replay
        },
        "the same call id sent again replayed the admission"
    );
    queue(backend, &new_call(&create(), conformance_start())).await?;
    assert_eq!(
        backend.admit(call.clone()).await?,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::Replay
        },
        "a replay stays a replay while other calls are made"
    );

    let lost_answer = new_call(&create(), conformance_start());
    fixture.faults().duplicate(1);
    assert_eq!(
        backend.admit(lost_answer.clone()).await?,
        Admission::Admitted {
            call_id: lost_answer.call_id,
            made: Made::Replay
        },
        "an admit whose answer was lost and which was sent again reports a replay, not a second making"
    );
    assert_eq!(
        record_of(backend, &lost_answer.call_id).await?.state,
        CallState::Admitted,
        "the call exists once, as the first send made it"
    );
    Ok(())
}

pub async fn f133_dispatch_reports_the_call_moving_from_admitted_to_queued<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    let spec = super::samples::dispatch_to(&super::samples::group(GROUP), call.deadline);

    assert_eq!(
        backend.dispatch(&call.call_id, spec.clone()).await?,
        Transition::Applied(made_new(
            call_moved(CallState::Admitted, CallState::Queued, None),
            Vec::new()
        )),
        "dispatching an admitted call queues it and moves no attempt"
    );
    assert_eq!(
        backend.dispatch(&call.call_id, spec).await?,
        Transition::Stale,
        "a dispatch sent again finds the call queued already: stale, and it moves nothing"
    );
    Ok(())
}

pub async fn f134_complete_reports_the_attempt_and_call_it_ended_and_a_replay_reports_none<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_result_ends_the_attempt_and_the_call(factory).await?;
    an_acknowledged_cancel_ends_a_stopping_attempt(factory).await?;
    a_result_whose_answer_was_lost_reports_a_replay(factory).await
}

async fn a_result_ends_the_attempt_and_the_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let call_ok = call_outcome(running.call_id(), OutcomeCode::Ok, Executed::Yes, 1);
    let attempt_ok = attempt_outcome(OutcomeCode::Ok, Executed::Yes);
    let ended = vec![attempt_moved(
        &running.attempt(),
        AttemptPhase::Running,
        AttemptPhase::Ended,
        Some(attempt_ok.clone()),
    )];

    assert_eq!(
        backend
            .complete(&running.attempt(), ok_result("done"), Next::Final)
            .await?,
        Completion::Accepted {
            is_final: true,
            moved: made_new(
                call_moved(
                    CallState::Running,
                    CallState::Completed,
                    Some(call_ok.clone())
                ),
                ended.clone()
            )
        },
        "an OK result ends the attempt and completes the call"
    );
    assert_eq!(
        backend
            .complete(&running.attempt(), ok_result("done"), Next::Final)
            .await?,
        Completion::Accepted {
            is_final: true,
            moved: made_again(
                CallState::Completed,
                Some(call_ok),
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Ended,
                    AttemptPhase::Ended,
                    Some(attempt_ok)
                )]
            )
        },
        "the same result sent again returns the original completion and says it is a replay that moved nothing"
    );
    assert_eq!(
        backend
            .complete(
                &running.attempt(),
                AttemptResult::Failed {
                    detail: "late".to_owned(),
                    detail_code: String::new()
                },
                Next::Final
            )
            .await?,
        Completion::AlreadyCompleted,
        "another result after the final one moves nothing"
    );
    Ok(())
}

async fn an_acknowledged_cancel_ends_a_stopping_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    backend
        .cancel(by_id(running.call_id()), cancel_request())
        .await?;

    assert_eq!(
        backend
            .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
            .await?,
        Completion::Accepted {
            is_final: true,
            moved: made_new(
                call_moved(
                    CallState::Running,
                    CallState::Completed,
                    Some(call_outcome(
                        running.call_id(),
                        OutcomeCode::Cancelled,
                        Executed::Unknown,
                        1
                    ))
                ),
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Ended,
                    Some(attempt_outcome(OutcomeCode::Cancelled, Executed::Unknown))
                )]
            )
        },
        "the acknowledgement ends the stopping attempt and completes the call CANCELLED"
    );
    Ok(())
}

async fn a_result_whose_answer_was_lost_reports_a_replay<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;

    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .complete(&running.attempt(), ok_result("done"), Next::Final)
            .await?,
        Completion::Accepted {
            is_final: true,
            moved: made_again(
                CallState::Completed,
                Some(call_outcome(
                    running.call_id(),
                    OutcomeCode::Ok,
                    Executed::Yes,
                    1
                )),
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Ended,
                    AttemptPhase::Ended,
                    Some(attempt_outcome(OutcomeCode::Ok, Executed::Yes))
                )]
            )
        },
        "a result whose answer was lost and which was sent again reports a replay, not a second ending"
    );
    Ok(())
}

pub async fn f135_resolve_reports_what_each_reason_ended_or_stopped<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_lost_attempt_ends_with_its_call(factory).await?;
    a_timed_out_attempt_stops_and_its_call_keeps_running(factory).await?;
    a_stop_grace_ends_a_stopping_attempt_and_the_call(factory).await?;
    a_queue_expiry_ends_a_call_no_attempt_ran(factory).await?;
    the_deadline_ends_a_call_nobody_claimed_and_stops_a_running_one(factory).await?;
    a_failure_the_core_decides_ends_the_call_or_the_attempt(factory).await
}

async fn a_lost_attempt_ends_with_its_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    fixture.clock().set(later(
        conformance_start(),
        super::samples::ATTEMPT_LEASE_TTL,
    ))?;

    assert_eq!(
        backend
            .resolve(of_attempt(
                ResolveReason::AttemptLost,
                &running.attempt(),
                Next::Final
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(
                CallState::Running,
                CallState::Completed,
                Some(call_outcome(
                    running.call_id(),
                    OutcomeCode::ResponderLost,
                    Executed::Unknown,
                    1
                ))
            ),
            vec![attempt_moved(
                &running.attempt(),
                AttemptPhase::Running,
                AttemptPhase::Ended,
                Some(attempt_outcome(
                    OutcomeCode::ResponderLost,
                    Executed::Unknown
                ))
            )]
        )),
        "a lost attempt ends, and its call ends RESPONDER_LOST"
    );
    Ok(())
}

async fn a_timed_out_attempt_stops_and_its_call_keeps_running<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_timers(backend, &create(), Some(20_000), None).await?;
    let running = run(&fixture, call).await?;
    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(20)))?;

    assert_eq!(
        backend
            .resolve(of_attempt(
                ResolveReason::AttemptTimedOut,
                &running.attempt(),
                Next::Stop {
                    pending_outcome: decided(OutcomeCode::ResponderFailed, "ATTEMPT_TIMEOUT")
                }
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(CallState::Running, CallState::Running, None),
            vec![attempt_moved(
                &running.attempt(),
                AttemptPhase::Running,
                AttemptPhase::Stopping,
                None
            )]
        )),
        "a timed out attempt starts stopping and its call keeps running with the pending outcome"
    );
    Ok(())
}

async fn a_stop_grace_ends_a_stopping_attempt_and_the_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_stop_grace(backend, &create(), STOP_GRACE).await?;
    let running = run(&fixture, call).await?;
    let cancelled_at = fixture.clock().advance(Duration::from_secs(1))?;
    backend
        .cancel(by_id(running.call_id()), cancel_request())
        .await?;
    fixture.clock().set(later(cancelled_at, STOP_GRACE))?;

    assert_eq!(
        backend
            .resolve(of_attempt(
                ResolveReason::StopGraceExpired,
                &running.attempt(),
                Next::Final
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(
                CallState::Running,
                CallState::Completed,
                Some(call_outcome(
                    running.call_id(),
                    OutcomeCode::Cancelled,
                    Executed::Unknown,
                    1
                ))
            ),
            vec![attempt_moved(
                &running.attempt(),
                AttemptPhase::Stopping,
                AttemptPhase::Ended,
                Some(attempt_outcome(OutcomeCode::Cancelled, Executed::Unknown))
            )]
        )),
        "the end of the stop grace ends the stopping attempt and completes the call with its pending outcome"
    );
    Ok(())
}

async fn a_queue_expiry_ends_a_call_no_attempt_ran<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    let queue_expires_at = later(conformance_start(), Duration::from_secs(5));
    backend
        .dispatch(
            &call.call_id,
            super::samples::dispatch_to(&super::samples::group(GROUP), queue_expires_at),
        )
        .await?;
    fixture.clock().set(queue_expires_at)?;

    assert_eq!(
        backend
            .resolve(of_attempt(
                ResolveReason::QueueExpired {
                    outcome: decided(OutcomeCode::NoResponders, "")
                },
                &super::samples::unicast_attempt(call.call_id, 1),
                Next::Final
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(
                CallState::Queued,
                CallState::Completed,
                Some(call_outcome(
                    call.call_id,
                    OutcomeCode::NoResponders,
                    Executed::No,
                    1
                ))
            ),
            Vec::new()
        )),
        "a queue expiry completes the call; the attempt never ran, so none moved"
    );
    Ok(())
}

async fn the_deadline_ends_a_call_nobody_claimed_and_stops_a_running_one<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let unclaimed = new_call(&create(), conformance_start());
    backend.admit(unclaimed.clone()).await?;
    fixture.clock().set(unclaimed.deadline)?;

    assert_eq!(
        backend
            .resolve(of_call(
                ResolveReason::Deadline,
                unclaimed.call_id,
                Next::Final
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(
                CallState::Admitted,
                CallState::Completed,
                Some(call_outcome(
                    unclaimed.call_id,
                    OutcomeCode::DeadlineExceeded,
                    Executed::No,
                    0
                ))
            ),
            Vec::new()
        )),
        "the deadline completes a call no attempt of which was claimed"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    fixture.clock().set(running.call.deadline)?;
    assert_eq!(
        backend
            .resolve(of_call(
                ResolveReason::Deadline,
                running.call_id(),
                Next::Final
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(CallState::Running, CallState::Running, None),
            vec![attempt_moved(
                &running.attempt(),
                AttemptPhase::Running,
                AttemptPhase::Stopping,
                None
            )]
        )),
        "the deadline of a running call stops its attempt and the call keeps running"
    );
    Ok(())
}

async fn a_failure_the_core_decides_ends_the_call_or_the_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let admitted = new_call(&create(), conformance_start());
    backend.admit(admitted.clone()).await?;
    assert_eq!(
        backend
            .resolve(of_unclaimed(
                ResolveReason::Fail {
                    outcome: decided(OutcomeCode::Unavailable, "")
                },
                admitted.call_id,
                1,
                Next::Final
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(
                CallState::Admitted,
                CallState::Completed,
                Some(call_outcome(
                    admitted.call_id,
                    OutcomeCode::Unavailable,
                    Executed::No,
                    0
                ))
            ),
            Vec::new()
        )),
        "a failure of a call no attempt of which was claimed completes it"
    );

    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    assert_eq!(
        backend
            .resolve(of_attempt(
                ResolveReason::Fail {
                    outcome: decided(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT")
                },
                &running.attempt(),
                Next::Final
            ))
            .await?,
        Transition::Applied(made_new(
            call_moved(
                CallState::Running,
                CallState::Completed,
                Some(with_detail_code(
                    call_outcome(
                        running.call_id(),
                        OutcomeCode::ResponderFailed,
                        Executed::Unknown,
                        1
                    ),
                    "DRAIN_TIMEOUT"
                ))
            ),
            vec![attempt_moved(
                &running.attempt(),
                AttemptPhase::Running,
                AttemptPhase::Ended,
                Some(with_detail_code(
                    attempt_outcome(OutcomeCode::ResponderFailed, Executed::Unknown),
                    "DRAIN_TIMEOUT"
                ))
            )]
        )),
        "a failure of a running attempt ends it and its call with the core's outcome"
    );
    Ok(())
}

pub async fn f136_cancel_reports_what_it_stopped_or_finished_and_a_repeat_reports_a_replay<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    cancelling_an_unclaimed_call_finishes_it(factory).await?;
    cancelling_a_running_call_stops_its_attempt(factory).await?;
    cancelling_a_finished_call_is_a_replay(factory).await
}

async fn cancelling_an_unclaimed_call_finishes_it<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    queue(backend, &call).await?;
    let cancelled = call_outcome(call.call_id, OutcomeCode::Cancelled, Executed::No, 1);

    assert_eq!(
        backend
            .cancel(by_id(call.call_id), cancel_request())
            .await?,
        CancelResult::Finished {
            call_id: call.call_id,
            outcome: cancelled.clone(),
            moved: made_new(
                call_moved(
                    CallState::Queued,
                    CallState::Completed,
                    Some(cancelled.clone())
                ),
                Vec::new()
            ),
        },
        "cancelling a queued call completes it CANCELLED; no attempt ran, so none moved"
    );
    assert_eq!(
        backend
            .cancel(by_id(call.call_id), cancel_request())
            .await?,
        CancelResult::Finished {
            call_id: call.call_id,
            outcome: cancelled.clone(),
            moved: made_again(CallState::Completed, Some(cancelled), Vec::new()),
        },
        "the same cancel sent again finds the call finished and reports a replay"
    );
    Ok(())
}

async fn cancelling_a_running_call_stops_its_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let stopping = vec![attempt_moved(
        &running.attempt(),
        AttemptPhase::Running,
        AttemptPhase::Stopping,
        None,
    )];

    assert_eq!(
        backend
            .cancel(by_id(running.call_id()), cancel_request())
            .await?,
        CancelResult::Stopping {
            call_id: running.call_id(),
            moved: made_new(
                call_moved(CallState::Running, CallState::Running, None),
                stopping.clone()
            ),
        },
        "cancelling a running call starts its attempt stopping; the call keeps running"
    );
    assert_eq!(
        backend
            .cancel(by_id(running.call_id()), cancel_request())
            .await?,
        CancelResult::Stopping {
            call_id: running.call_id(),
            moved: made_again(
                CallState::Running,
                None,
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Stopping,
                    None
                )]
            ),
        },
        "a cancel sent again finds the attempt stopping and reports a replay"
    );
    Ok(())
}

async fn cancelling_a_finished_call_is_a_replay<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    backend
        .complete(&running.attempt(), ok_result("done"), Next::Final)
        .await?;
    let ok = call_outcome(running.call_id(), OutcomeCode::Ok, Executed::Yes, 1);

    assert_eq!(
        backend
            .cancel(by_id(running.call_id()), cancel_request())
            .await?,
        CancelResult::Finished {
            call_id: running.call_id(),
            outcome: ok.clone(),
            moved: made_again(CallState::Completed, Some(ok.clone()), Vec::new()),
        },
        "cancelling a completed call changes nothing and reports a replay of its outcome"
    );

    let lost_answer = run(&fixture, new_call(&create(), conformance_start())).await?;
    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .cancel(by_id(lost_answer.call_id()), cancel_request())
            .await?,
        CancelResult::Stopping {
            call_id: lost_answer.call_id(),
            moved: made_again(
                CallState::Running,
                None,
                vec![attempt_moved(
                    &lost_answer.attempt(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Stopping,
                    None
                )]
            ),
        },
        "a cancel whose answer was lost and which was sent again reports a replay, not a second stop"
    );
    Ok(())
}
