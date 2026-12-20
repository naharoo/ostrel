use std::time::Duration;

use bytes::Bytes;
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Executed, Outcome, OutcomeCode};
use prost::Message as _;

use super::events::{await_event, next_event};
use super::samples::{ATTEMPT_LEASE_TTL, later, new_call, op, unicast_attempt};
use super::scenarios::{
    CallOutcome, app_error, attempt_outcome, call_outcome, call_with_stop_grace, completed_record,
    decided, declared_error, entries_due_for, long_after_deadline, ok_result, queue, record_of,
    run, with_declared_error, with_detail_code,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    AppErrorBlob, AttemptResult, CallSelector, CallState, CancelRequest, Channel, Completion,
    Event, Made, Moved, NewCall, Next, Resolve, ResolveReason, ResolveTarget,
};
use crate::{Backend, BackendError};

const STOP_GRACE: Duration = Duration::from_secs(5);

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

fn attempt_resolve(reason: ResolveReason, attempt: AttemptRef) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt),
        next: Next::Final,
    }
}

fn failed(detail_code: &str) -> AttemptResult {
    AttemptResult::Failed {
        detail: "handler crashed".to_owned(),
        detail_code: detail_code.to_owned(),
    }
}

pub async fn f34_the_first_result_of_an_attempt_wins<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    race_results(factory, ok_result("order 42"), app_error(false), true).await?;
    race_results(factory, app_error(false), ok_result("order 42"), false).await?;
    Ok(())
}

/// Two results of one attempt race: the first to reach the Backend wins, the other finds the attempt completed.
/// The results race in both orders, so the winning result is not always the one that is sent first.
async fn race_results<F: BackendFactory>(
    factory: &F,
    first: AttemptResult,
    second: AttemptResult,
    first_is_ok: bool,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), conformance_start()),
    )
    .await?;
    let attempt = running.attempt();
    let before = record_of(backend, &running.call_id()).await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    let completed_at = fixture.clock().advance(Duration::from_secs(1))?;

    let (by_first, by_second) = tokio::join!(
        backend.complete(&attempt, first, Next::Final),
        backend.complete(&attempt, second, Next::Final),
    );
    let (by_first, by_second) = (by_first?, by_second?);

    let won =
        |completion: &Completion| matches!(completion, Completion::Accepted { is_final: true, .. });
    assert!(
        (won(&by_first) && by_second == Completion::AlreadyCompleted)
            || (by_first == Completion::AlreadyCompleted && won(&by_second)),
        "exactly one of two racing results wins and the other is already completed: {by_first:?}, {by_second:?}"
    );
    let (call_won, attempt_won) = if won(&by_first) == first_is_ok {
        (
            call_outcome(running.call_id(), OutcomeCode::Ok, Executed::Yes, 1),
            attempt_outcome(OutcomeCode::Ok, Executed::Yes),
        )
    } else {
        (
            with_declared_error(
                call_outcome(running.call_id(), OutcomeCode::AppError, Executed::Yes, 1),
                false,
            ),
            with_declared_error(attempt_outcome(OutcomeCode::AppError, Executed::Yes), false),
        )
    };
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed_record(&before, &call_won, &attempt_won, completed_at),
        "the call completed with the winning result, executed YES, when it was accepted"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Completed,
        },
        "completing the call is published on its channel"
    );
    Ok(())
}

pub async fn f36_a_result_after_the_final_one_is_already_completed<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let create = op("acme.orders.v1.Orders/Create");

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    backend
        .complete(&running.attempt(), ok_result("first"), Next::Final)
        .await?;
    let completed = record_of(backend, &running.call_id()).await?;
    for loser in [
        ok_result("second"),
        app_error(false),
        app_error(true),
        failed(""),
        AttemptResult::Cancelled,
    ] {
        assert_eq!(
            backend
                .complete(&running.attempt(), loser.clone(), Next::Final)
                .await?,
            Completion::AlreadyCompleted,
            "{loser:?} after the accepted result loses"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed,
        "losing results change nothing"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    fixture
        .clock()
        .set(later(conformance_start(), ATTEMPT_LEASE_TTL))?;
    backend
        .resolve(attempt_resolve(
            ResolveReason::AttemptLost,
            running.attempt(),
        ))
        .await?;
    assert_eq!(
        backend
            .complete(&running.attempt(), ok_result("late"), Next::Final)
            .await?,
        Completion::AlreadyCompleted,
        "a late result after the attempt was lost loses"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(call_outcome(
            running.call_id(),
            OutcomeCode::ResponderLost,
            Executed::Unknown,
            1
        )),
        "the call stays RESPONDER_LOST"
    );
    Ok(())
}

pub async fn f39_every_final_end_of_a_running_call_releases_its_expiry_entries<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let ends: [(&str, End, OutcomeCode); 9] = [
        ("an OK", End::Complete(ok_result("done")), OutcomeCode::Ok),
        (
            "a non-retryable declared error",
            End::Complete(app_error(false)),
            OutcomeCode::AppError,
        ),
        (
            "a retryable declared error",
            End::Complete(app_error(true)),
            OutcomeCode::AppError,
        ),
        (
            "a failure",
            End::Complete(failed("")),
            OutcomeCode::ResponderFailed,
        ),
        (
            "an unrequested cancel",
            End::Complete(AttemptResult::Cancelled),
            OutcomeCode::ResponderFailed,
        ),
        (
            "a cancel acknowledged",
            End::CancelAcknowledged,
            OutcomeCode::Cancelled,
        ),
        (
            "a cancel ignored until its stop grace",
            End::CancelIgnored,
            OutcomeCode::Cancelled,
        ),
        ("a lost lease", End::LeaseLost, OutcomeCode::ResponderLost),
        (
            "a failure the node reports",
            End::Fail,
            OutcomeCode::ResponderFailed,
        ),
    ];
    for (what, end, code) in ends {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(&fixture, call_with_every_attempt_entry(backend).await?).await?;
        let mut call_events = backend
            .subscribe(&[Channel::Call(running.call_id())])
            .await?;

        end.apply(&fixture, &running.attempt()).await?;

        let record = record_of(backend, &running.call_id()).await?;
        assert_eq!(
            (record.state, record.outcome.map(|outcome| outcome.code)),
            (CallState::Completed, Some(code.into())),
            "{what} completes the call"
        );
        await_event(
            &mut call_events,
            &Event::CallChanged {
                call_id: running.call_id(),
                state: CallState::Completed,
            },
        )
        .await?;
        assert_eq!(
            entries_due_for(
                &fixture,
                running.call_id(),
                long_after_deadline(&running.call)
            )
            .await?,
            Vec::new(),
            "after {what} no expiry entry of the call or its attempt is left"
        );
    }
    Ok(())
}

/// A call with an attempt timeout, a progress interval and a stop grace, so its attempt has every entry.
#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
async fn call_with_every_attempt_entry<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<NewCall, ConformanceError> {
    let mut call =
        call_with_stop_grace(backend, &op("acme.orders.v1.Orders/Create"), STOP_GRACE).await?;
    let policy = call
        .record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot");
    policy.attempt_timeout_ms = Some(20_000);
    policy.progress_interval_ms = Some(10_000);
    Ok(call)
}

/// A way a running attempt ends that makes its call final.
enum End {
    Complete(AttemptResult),
    CancelAcknowledged,
    CancelIgnored,
    LeaseLost,
    Fail,
}

impl End {
    async fn apply<B: Backend>(
        self,
        fixture: &ConformanceFixture<B>,
        attempt: &AttemptRef,
    ) -> Result<(), ConformanceError> {
        let backend = fixture.backend();
        let call = CallSelector::CallId(attempt.call_id);
        match self {
            Self::Complete(result) => {
                backend.complete(attempt, result, Next::Final).await?;
            }
            Self::CancelAcknowledged => {
                backend.cancel(call, cancel_request()).await?;
                backend
                    .complete(attempt, AttemptResult::Cancelled, Next::Final)
                    .await?;
            }
            Self::CancelIgnored => {
                let cancelled_at = backend.now().await?;
                backend.cancel(call, cancel_request()).await?;
                fixture.clock().set(later(cancelled_at, STOP_GRACE))?;
                backend
                    .resolve(attempt_resolve(
                        ResolveReason::StopGraceExpired,
                        attempt.clone(),
                    ))
                    .await?;
            }
            Self::LeaseLost => {
                fixture
                    .clock()
                    .set(later(conformance_start(), ATTEMPT_LEASE_TTL))?;
                backend
                    .resolve(attempt_resolve(ResolveReason::AttemptLost, attempt.clone()))
                    .await?;
            }
            Self::Fail => {
                backend
                    .resolve(attempt_resolve(
                        ResolveReason::Fail {
                            outcome: decided(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT"),
                        },
                        attempt.clone(),
                    ))
                    .await?;
            }
        }
        Ok(())
    }
}

pub async fn f81_complete_replayed_exactly_returns_the_original_completion<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let create = op("acme.orders.v1.Orders/Create");
    for result in [ok_result("done"), failed("")] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(&fixture, new_call(&create, conformance_start())).await?;
        let accepted = backend
            .complete(&running.attempt(), result.clone(), Next::Final)
            .await?;
        let completed = record_of(backend, &running.call_id()).await?;
        fixture.clock().advance(Duration::from_secs(1))?;

        assert!(
            matches!(accepted, Completion::Accepted { is_final: true, .. }),
            "{result:?} completes the call"
        );
        let replayed = backend
            .complete(&running.attempt(), result.clone(), Next::Final)
            .await?;
        assert!(
            matches!(
                (&accepted, &replayed),
                (
                    Completion::Accepted { is_final: first, moved: original },
                    Completion::Accepted { is_final: again, moved: replay },
                ) if first == again
                    && replay.made == Made::Replay
                    && replay.call.entered == original.call.entered
                    && replay.call.outcome == original.call.outcome
            ),
            "an exact replay of {result:?} returns the original completion, as a replay: {accepted:?}, {replayed:?}"
        );
        assert_eq!(
            record_of(backend, &running.call_id()).await?,
            completed,
            "the replay changes nothing"
        );
        assert_eq!(
            backend
                .complete(&running.attempt(), ok_result("other"), Next::Final)
                .await?,
            Completion::AlreadyCompleted,
            "another result of the same attempt is no replay"
        );
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    fixture.faults().duplicate(1);
    assert!(
        matches!(
            backend
                .complete(&running.attempt(), ok_result("done"), Next::Final)
                .await?,
            Completion::Accepted {
                is_final: true,
                moved: Moved {
                    made: Made::Replay,
                    ..
                }
            }
        ),
        "a completion executed twice, as after a lost reply, is accepted as a replay"
    );
    Ok(())
}

pub async fn f119_a_non_winning_result_of_the_current_attempt_ends_the_call_as_next_decides<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let crashed = |outcome: Outcome| Outcome {
        detail: "handler crashed".to_owned(),
        detail_code: "PANIC".to_owned(),
        ..outcome
    };
    let cases: [(&str, AttemptResult, Outcome, CallOutcome); 3] = [
        (
            "a retryable declared error",
            app_error(true),
            with_declared_error(attempt_outcome(OutcomeCode::AppError, Executed::No), true),
            |call_id| {
                with_declared_error(
                    call_outcome(call_id, OutcomeCode::AppError, Executed::No, 1),
                    true,
                )
            },
        ),
        (
            "a failure",
            failed("PANIC"),
            crashed(attempt_outcome(
                OutcomeCode::ResponderFailed,
                Executed::Unknown,
            )),
            |call_id| Outcome {
                detail: "handler crashed".to_owned(),
                detail_code: "PANIC".to_owned(),
                ..call_outcome(call_id, OutcomeCode::ResponderFailed, Executed::Unknown, 1)
            },
        ),
        (
            "a cancel nobody requested",
            AttemptResult::Cancelled,
            with_detail_code(
                attempt_outcome(OutcomeCode::ResponderFailed, Executed::Unknown),
                "UNREQUESTED_CANCEL",
            ),
            |call_id| {
                with_detail_code(
                    call_outcome(call_id, OutcomeCode::ResponderFailed, Executed::Unknown, 1),
                    "UNREQUESTED_CANCEL",
                )
            },
        ),
    ];
    for (what, result, attempt_ended, call_ended) in cases {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(
            &fixture,
            new_call(&op("acme.orders.v1.Orders/Create"), conformance_start()),
        )
        .await?;
        let before = record_of(backend, &running.call_id()).await?;

        let completion = backend
            .complete(&running.attempt(), result, Next::Final)
            .await?;

        assert!(
            matches!(completion, Completion::Accepted { is_final: true, .. }),
            "{what} with a final continuation is accepted as final"
        );
        assert_eq!(
            record_of(backend, &running.call_id()).await?,
            completed_record(
                &before,
                &call_ended(running.call_id()),
                &attempt_ended,
                conformance_start()
            ),
            "{what} ends the attempt and the call with its outcome"
        );
    }
    refuses_results_without_a_claimed_attempt_or_with_a_stop(factory).await
}

async fn refuses_results_without_a_claimed_attempt_or_with_a_stop<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let create = op("acme.orders.v1.Orders/Create");
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    let queued = new_call(&create, conformance_start());
    queue(backend, &queued).await?;
    let unclaimed: [(&str, AttemptRef); 3] = [
        (
            "the attempt of a queued call",
            unicast_attempt(queued.call_id, 1),
        ),
        (
            "an attempt never dispatched",
            unicast_attempt(running.call_id(), 2),
        ),
        (
            "an attempt of an unknown call",
            unicast_attempt(CallId::generate(), 1),
        ),
    ];
    for (what, attempt) in unclaimed {
        assert_eq!(
            backend
                .complete(&attempt, ok_result("done"), Next::Final)
                .await?,
            Completion::Gone,
            "a result for {what} finds no claimed attempt"
        );
    }
    let stopped = backend
        .complete(
            &running.attempt(),
            app_error(true),
            Next::Stop {
                pending_outcome: decided(OutcomeCode::DeadlineExceeded, ""),
            },
        )
        .await;
    assert!(
        matches!(stopped, Err(BackendError::Invalid { .. })),
        "a result ends its attempt, so it cannot keep it live and stopping: {stopped:?}"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.state,
        CallState::Running,
        "none of the refused results changed the running call"
    );
    assert_eq!(
        record_of(backend, &queued.call_id).await?.state,
        CallState::Queued,
        "nor the queued one"
    );
    Ok(())
}

pub async fn f125_a_declared_error_is_returned_readable_and_a_malformed_one_is_refused<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for retryable in [false, true] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(
            &fixture,
            new_call(&op("acme.orders.v1.Orders/Create"), conformance_start()),
        )
        .await?;

        backend
            .complete(&running.attempt(), app_error(retryable), Next::Final)
            .await?;

        let record = record_of(backend, &running.call_id()).await?;
        let attempt_errors = record
            .branches
            .iter()
            .flat_map(|branch| branch.attempts.iter())
            .map(|attempt| {
                attempt
                    .outcome
                    .as_ref()
                    .and_then(|outcome| outcome.app_error.clone())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            (
                record.outcome.and_then(|outcome| outcome.app_error),
                attempt_errors
            ),
            (
                Some(declared_error(retryable)),
                vec![Some(declared_error(retryable))]
            ),
            "the call and its attempt carry the declared error (retryable: {retryable}) with its type, \
             message and flag readable and its payload as the node stored it"
        );
    }
    refuses_malformed_declared_errors(factory).await
}

async fn refuses_malformed_declared_errors<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), conformance_start()),
    )
    .await?;
    let unchanged = record_of(backend, &running.call_id()).await?;
    let blob = |error: AppError| AppErrorBlob(Bytes::from(error.encode_to_vec()));
    let malformed = [
        (
            "bytes that are no encoded AppError",
            AppErrorBlob(Bytes::from_static(&[0x0a, 0x05, b'a'])),
            false,
        ),
        (
            "an AppError that names no error type",
            blob(AppError {
                r#type: String::new(),
                ..declared_error(false)
            }),
            false,
        ),
        (
            "an AppError whose retryable flag the result contradicts",
            blob(declared_error(true)),
            false,
        ),
    ];
    for (what, err, retryable) in malformed {
        let refused = backend
            .complete(
                &running.attempt(),
                AttemptResult::AppError { err, retryable },
                Next::Final,
            )
            .await;
        assert!(
            matches!(refused, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {refused:?}"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        unchanged,
        "refused results change nothing"
    );
    assert!(
        matches!(
            backend
                .complete(&running.attempt(), app_error(false), Next::Final)
                .await?,
            Completion::Accepted { is_final: true, .. }
        ),
        "the attempt still takes a well-formed result"
    );
    Ok(())
}
