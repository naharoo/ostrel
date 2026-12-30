//! First-wins across attempts: an attempt that stopped for a retry stays live and non-current, can still win, and
//! ends only itself; a pending outcome waits for it, and the call holds its slots until it ends.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::NodeId;

use super::dedup::{attached, idempotent, in_flight, record};
use super::events::next_event;
use super::quotas::{admit_under, slots, throttled};
use super::retrying::{
    ONE_MICROSECOND, TimedOut, accepted, applied, attempt_moved, attempt_of, branch_of, by_id,
    call_moved, call_moved_admitted_at, cancel_request, claim_one, claimed_of, create, deadline_of,
    leading_to, lost, made_new, plain_call, retry_due_of, retrying_after, standing,
    timed_out_for_retry,
};
use super::samples::{ATTEMPT_LEASE_TTL, earlier, later, redelivery_until, session};
use super::scenarios::{
    app_error, attempt_outcome, call_outcome, entries_due_for, ok_result, record_of,
};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{
    Admission, AttemptPhase, AttemptProgress, AttemptResult, AttemptState, CallState, CancelResult,
    Channel, Completion, Event, ExpiryKind, Next, ResolveReason, StoppingMark, Transition,
};

const GRACE: Duration = Duration::from_secs(5);
const MINUTE: Duration = Duration::from_secs(60);
const SHORT_TIMEOUT: Duration = Duration::from_secs(25);
const REASON: &str = "ATTEMPT_TIMEOUT";

fn heartbeat(attempt: &AttemptRef, node_id: NodeId) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: attempt.clone(),
        session_id: session("responder-session"),
        node_id,
        lease_ttl: ATTEMPT_LEASE_TTL,
        progress: None,
    }
}

fn cancelled_attempt() -> Outcome {
    attempt_outcome(OutcomeCode::Cancelled, Executed::Unknown)
}

fn failed_attempt() -> (AttemptResult, Outcome) {
    (
        AttemptResult::Failed {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
        },
        Outcome {
            detail: "boom".to_owned(),
            detail_code: "BOOM".to_owned(),
            ..attempt_outcome(OutcomeCode::ResponderFailed, Executed::Unknown)
        },
    )
}

async fn timed_out<B: Backend>(
    fixture: &ConformanceFixture<B>,
    stop_grace: Duration,
    call_timeout: Duration,
    retry_after: Duration,
) -> Result<TimedOut, ConformanceError> {
    let call = plain_call(fixture.backend()).await?;
    timed_out_for_retry(fixture, call, stop_grace, call_timeout, retry_after).await
}

pub async fn f97_a_stopping_attempt_stays_live_and_non_current_while_the_next_attempt_waits_in_backoff<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f97_entries(factory).await?;
    f97_cancel_ack(factory).await?;
    f97_lease_expiry(factory).await?;
    Ok(())
}

async fn f97_entries<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    assert_eq!(
        stopped.answer,
        applied(
            leading_to(
                call_moved(CallState::Running, CallState::Backoff, None),
                retrying_after(OutcomeCode::DeadlineExceeded, 2, stopped.retry_at)
            ),
            vec![attempt_moved(
                &stopped.first(),
                AttemptPhase::Running,
                AttemptPhase::Stopping,
                None
            )]
        ),
        "the attempt timeout stops the attempt and sends the call to BACKOFF in one transition"
    );
    let branch = branch_of(backend, &call_id).await?;
    assert_eq!(
        standing(&branch),
        (CallState::Backoff, 2, 1, 0, None, None),
        "the current attempt is 2 and no pending outcome is set"
    );
    let first = attempt_of(&branch, 1).ok_or(ConformanceError::Setup {
        what: "the first attempt is recorded",
    })?;
    assert_eq!(
        (first.stopping.clone(), first.ended_at),
        (
            Some(StoppingMark {
                reason: REASON.to_owned(),
                since: stopped.stopped_at
            }),
            None
        ),
        "attempt 1 is stopping and live"
    );
    assert_eq!(
        entries_due_for(
            &fixture,
            call_id,
            later(conformance_start(), Duration::from_secs(30))
        )
        .await?
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>(),
        vec![
            ExpiryKind::AttemptLease,
            ExpiryKind::StopGrace,
            ExpiryKind::RetryDue
        ],
        "the stopping attempt keeps its lease, has a stop grace and no timers, and the retry has its entry"
    );

    Ok(())
}

async fn f97_cancel_ack<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    assert_eq!(
        backend
            .complete(&stopped.first(), AttemptResult::Cancelled, Next::Final)
            .await?,
        accepted(
            false,
            made_new(
                call_moved(CallState::Backoff, CallState::Backoff, None),
                vec![attempt_moved(
                    &stopped.first(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Ended,
                    Some(cancelled_attempt())
                )]
            )
        ),
        "the cancel ack of the stopping attempt ends only that attempt"
    );
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Backoff, 2, 1, 0, None, None),
        "the call neither finished nor redelivered: it waits for the retry"
    );
    assert_eq!(
        claim_one(
            backend,
            &stopped.running.responder,
            "none",
            ATTEMPT_LEASE_TTL
        )
        .await?,
        None,
        "nothing is queued for the responder"
    );
    stopped.set_clock_to(&fixture, stopped.retry_at)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        retry_due_of(call_id)
    );
    let second = stopped.second_attempt_claimed(&fixture).await?;
    assert_eq!(
        second.attempt_ref,
        stopped.second(),
        "attempt 2 is dispatched at the retry time"
    );
    backend
        .complete(&second.attempt_ref, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 2))
    );

    Ok(())
}

async fn f97_lease_expiry<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(30)).await?;
    let call_id = stopped.call_id();
    let lease_ends = later(conformance_start(), ATTEMPT_LEASE_TTL);
    fixture.clock().set(lease_ends)?;
    assert_eq!(
        backend
            .resolve(lost(
                &stopped.first(),
                redelivery_until(stopped.running.call.deadline())
            ))
            .await?,
        applied(
            call_moved(CallState::Backoff, CallState::Backoff, None),
            vec![attempt_moved(
                &stopped.first(),
                AttemptPhase::Stopping,
                AttemptPhase::Ended,
                Some(attempt_outcome(
                    OutcomeCode::ResponderLost,
                    Executed::Unknown
                ))
            )]
        ),
        "the lease expiry of a non-current attempt ends only it, whatever continuation was sent"
    );
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Backoff, 2, 1, 0, None, None),
        "no redelivery, no completion"
    );
    assert_eq!(
        entries_due_for(&fixture, call_id, lease_ends).await?,
        Vec::new(),
        "nothing is queued and no entry of the ended attempt is left"
    );
    stopped.set_clock_to(&fixture, stopped.retry_at)?;
    stopped.second_attempt_queued(&fixture).await?;

    Ok(())
}

/// The call's outcome when an attempt of two won.
fn ok(call_id: CallId) -> Outcome {
    call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 2)
}

pub async fn f35_a_late_completion_of_an_older_attempt_wins_if_it_is_first<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f35_the_older_attempt_first(factory).await?;
    f35_the_current_attempt_first(factory).await?;
    Ok(())
}

async fn f35_the_older_attempt_first<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, Duration::ZERO, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    let second = stopped.second_attempt_claimed(&fixture).await?;
    let node_id = stopped.running.responder.node_id;
    let mut node_events = backend.subscribe(&[Channel::Node(node_id)]).await?;

    assert_eq!(
        backend
            .complete(&stopped.first(), ok_result("late"), Next::Final)
            .await?,
        accepted(
            true,
            made_new(
                call_moved(CallState::Running, CallState::Completed, Some(ok(call_id))),
                vec![
                    attempt_moved(
                        &stopped.first(),
                        AttemptPhase::Stopping,
                        AttemptPhase::Ended,
                        Some(attempt_outcome(OutcomeCode::Ok, Executed::Yes))
                    ),
                    attempt_moved(
                        &second.attempt_ref,
                        AttemptPhase::Running,
                        AttemptPhase::Ended,
                        Some(cancelled_attempt())
                    )
                ]
            )
        ),
        "the older attempt's OK wins: the call completes and the running current attempt is superseded"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: second.attempt_ref.clone(),
            reason: "SUPERSEDED".to_owned()
        },
        "the superseded attempt's node is told to cancel it"
    );
    assert_eq!(
        backend
            .progress(&[
                heartbeat(&stopped.first(), node_id),
                heartbeat(&second.attempt_ref, node_id)
            ])
            .await?,
        vec![AttemptState::Gone, AttemptState::Gone],
        "both attempts are gone for their next heartbeat"
    );
    assert_eq!(
        backend
            .complete(&second.attempt_ref, ok_result("second"), Next::Final)
            .await?,
        Completion::AlreadyCompleted,
        "the current attempt's own OK comes second"
    );
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(ok(call_id))
    );
    Ok(())
}

async fn f35_the_current_attempt_first<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, Duration::ZERO, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    let second = stopped.second_attempt_claimed(&fixture).await?;
    assert_eq!(
        backend
            .complete(&second.attempt_ref, ok_result("second"), Next::Final)
            .await?,
        accepted(
            true,
            made_new(
                call_moved(CallState::Running, CallState::Completed, Some(ok(call_id))),
                vec![
                    attempt_moved(
                        &stopped.first(),
                        AttemptPhase::Stopping,
                        AttemptPhase::Ended,
                        Some(cancelled_attempt())
                    ),
                    attempt_moved(
                        &second.attempt_ref,
                        AttemptPhase::Running,
                        AttemptPhase::Ended,
                        Some(attempt_outcome(OutcomeCode::Ok, Executed::Yes))
                    )
                ]
            )
        ),
        "the current attempt's OK wins and ends the stopping older attempt"
    );
    assert_eq!(
        backend
            .complete(&stopped.first(), ok_result("late"), Next::Final)
            .await?,
        Completion::AlreadyCompleted,
        "the older attempt came second"
    );
    Ok(())
}

pub async fn f77_a_non_current_attempts_failure_cancel_or_retryable_error_does_not_end_the_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let (failed, failed_outcome) = failed_attempt();
    let results = [
        (
            "a cancel ack",
            AttemptResult::Cancelled,
            cancelled_attempt(),
        ),
        ("a failure", failed, failed_outcome),
        (
            "a retryable error",
            app_error(true),
            super::scenarios::with_declared_error(
                attempt_outcome(OutcomeCode::AppError, Executed::No),
                true,
            ),
        ),
    ];
    for (what, result, ended) in results {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(2)).await?;
        let call_id = stopped.call_id();
        let second = stopped.second_attempt_claimed(&fixture).await?;

        assert_eq!(
            backend
                .complete(&stopped.first(), result, Next::Final)
                .await?,
            accepted(
                false,
                made_new(
                    call_moved(CallState::Running, CallState::Running, None),
                    vec![attempt_moved(
                        &stopped.first(),
                        AttemptPhase::Stopping,
                        AttemptPhase::Ended,
                        Some(ended)
                    )]
                )
            ),
            "{what} of the non-current attempt ends that attempt only"
        );
        let branch = branch_of(backend, &call_id).await?;
        assert_eq!(
            standing(&branch),
            (CallState::Running, 2, 1, 0, None, None),
            "{what}: the call still runs with its current attempt, no pending outcome and no retry"
        );
        assert_eq!(
            attempt_of(&branch, 2).map(|attempt| attempt.ended_at),
            Some(None),
            "{what}: the current attempt is untouched"
        );
        backend
            .complete(&second.attempt_ref, ok_result("done"), Next::Final)
            .await?;
        assert_eq!(
            record_of(backend, &call_id).await?.outcome,
            Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 2)),
            "{what}: the current attempt still completes the call"
        );
    }
    Ok(())
}

pub async fn f87_a_non_current_stopping_attempt_answers_cancel_requested_can_win_and_ends_only_itself<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(20)).await?;
    let call_id = stopped.call_id();
    let node_id = stopped.running.responder.node_id;
    assert_eq!(
        backend
            .progress(&[heartbeat(&stopped.first(), node_id)])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: REASON.to_owned()
        }],
        "a heartbeat of the non-current stopping attempt is answered CANCEL_REQUESTED"
    );
    assert_eq!(
        backend
            .complete(&stopped.first(), ok_result("late"), Next::Final)
            .await?,
        accepted(
            true,
            made_new(
                call_moved(
                    CallState::Backoff,
                    CallState::Completed,
                    Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 1))
                ),
                vec![attempt_moved(
                    &stopped.first(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Ended,
                    Some(attempt_outcome(OutcomeCode::Ok, Executed::Yes))
                )]
            )
        ),
        "it can still win while the retry waits in BACKOFF"
    );
    assert_eq!(
        entries_due_for(&fixture, call_id, stopped.running.call.deadline()).await?,
        Vec::new(),
        "the win removed the RetryDue entry with the rest"
    );
    assert_eq!(
        backend
            .progress(&[heartbeat(&stopped.first(), node_id)])
            .await?,
        vec![AttemptState::Gone],
        "an ended attempt is gone"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(30)).await?;
    let call_id = stopped.call_id();
    let grace_ends = later(stopped.stopped_at, GRACE);
    fixture.clock().set(earlier(grace_ends, ONE_MICROSECOND))?;
    let grace_ended = super::retrying::of_attempt(
        ResolveReason::StopGraceExpired,
        &stopped.first(),
        Next::Final,
    );
    assert_eq!(
        backend.resolve(grace_ended.clone()).await?,
        Transition::Stale,
        "the stop grace has not ended"
    );
    fixture.clock().set(grace_ends)?;
    assert_eq!(
        backend.resolve(grace_ended).await?,
        applied(
            call_moved(CallState::Backoff, CallState::Backoff, None),
            vec![attempt_moved(
                &stopped.first(),
                AttemptPhase::Stopping,
                AttemptPhase::Ended,
                Some(attempt_outcome(
                    OutcomeCode::DeadlineExceeded,
                    Executed::Unknown
                ))
            )]
        ),
        "the stop grace of the non-current attempt ends only it, with no pending outcome to complete the call"
    );
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Backoff, 2, 1, 0, None, None)
    );
    Ok(())
}

pub async fn f88_a_cancel_or_the_deadline_while_the_next_attempt_waits_leaves_the_call_running_until_the_stopping_attempt_ends<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f88_cancel_with_the_next_queued(factory).await?;
    f88_cancel_in_backoff(factory).await?;
    f88_deadline_with_the_next_queued(factory).await?;
    Ok(())
}

async fn f88_cancel_with_the_next_queued<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, Duration::ZERO, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    stopped.second_attempt_queued(&fixture).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(stopped.running.responder.node_id)])
        .await?;

    assert_eq!(
        backend.cancel(by_id(call_id), cancel_request()).await?,
        CancelResult::Stopping {
            call_id,
            moved: made_new(
                call_moved(CallState::Queued, CallState::Running, None),
                Vec::new()
            )
        },
        "a cancel while attempt 2 is queued and attempt 1 stops keeps the call running"
    );
    let branch = branch_of(backend, &call_id).await?;
    assert_eq!(
        standing(&branch),
        (
            CallState::Running,
            2,
            1,
            0,
            Some(call_outcome(
                call_id,
                OutcomeCode::Cancelled,
                Executed::Unknown,
                2
            )),
            None
        ),
        "the pending outcome is CANCELLED and the call is not complete"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: stopped.first(),
            reason: cancel_request().reason
        },
        "the cancel's reason is forwarded to the stopping attempt"
    );
    assert_eq!(
        claim_one(
            backend,
            &stopped.running.responder,
            "none",
            ATTEMPT_LEASE_TTL
        )
        .await?,
        None,
        "the queued invocation was deleted"
    );
    assert_eq!(
        backend
            .complete(&stopped.first(), AttemptResult::Cancelled, Next::Final)
            .await?,
        accepted(
            true,
            made_new(
                call_moved(
                    CallState::Running,
                    CallState::Completed,
                    Some(call_outcome(
                        call_id,
                        OutcomeCode::Cancelled,
                        Executed::Unknown,
                        2
                    ))
                ),
                vec![attempt_moved(
                    &stopped.first(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Ended,
                    Some(cancelled_attempt())
                )]
            )
        ),
        "when attempt 1 acknowledges, the call completes with the pending outcome"
    );

    Ok(())
}

async fn f88_cancel_in_backoff<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, Duration::ZERO, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    assert_eq!(
        backend.cancel(by_id(call_id), cancel_request()).await?,
        CancelResult::Stopping {
            call_id,
            moved: made_new(
                call_moved(CallState::Backoff, CallState::Running, None),
                Vec::new()
            )
        },
        "a cancel in BACKOFF with a live stopping attempt keeps the call running"
    );
    assert_eq!(
        entries_due_for(&fixture, call_id, stopped.retry_at).await?,
        Vec::new(),
        "the RetryDue entry was removed"
    );
    assert!(matches!(
        backend
            .complete(&stopped.first(), AttemptResult::Cancelled, Next::Final)
            .await?,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(call_outcome(
            call_id,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        )),
        "the retry was never dispatched, so one attempt was made"
    );

    Ok(())
}

async fn f88_deadline_with_the_next_queued<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(
        &fixture,
        Duration::ZERO,
        SHORT_TIMEOUT,
        Duration::from_secs(2),
    )
    .await?;
    let call_id = stopped.call_id();
    stopped.second_attempt_queued(&fixture).await?;
    fixture.clock().set(stopped.running.call.deadline())?;
    assert_eq!(
        backend.resolve(deadline_of(call_id)).await?,
        applied(
            call_moved(CallState::Queued, CallState::Running, None),
            Vec::new()
        ),
        "the deadline while attempt 2 is queued and attempt 1 stops keeps the call running"
    );
    assert_eq!(
        claim_one(
            backend,
            &stopped.running.responder,
            "none",
            ATTEMPT_LEASE_TTL
        )
        .await?,
        None,
        "the queued invocation was deleted"
    );
    assert_eq!(
        backend
            .complete(&stopped.first(), AttemptResult::Cancelled, Next::Final)
            .await?,
        accepted(
            true,
            made_new(
                call_moved(
                    CallState::Running,
                    CallState::Completed,
                    Some(call_outcome(
                        call_id,
                        OutcomeCode::DeadlineExceeded,
                        Executed::Unknown,
                        2
                    ))
                ),
                vec![attempt_moved(
                    &stopped.first(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Ended,
                    Some(cancelled_attempt())
                )]
            )
        ),
        "the call completes DEADLINE_EXCEEDED when the stopping attempt ends"
    );

    Ok(())
}

pub async fn f96_two_stopping_attempts_at_the_deadline_complete_the_call_when_the_last_ends<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for last_ends_by_lease in [false, true] {
        f96_at_the_deadline(factory, last_ends_by_lease).await?;
    }
    Ok(())
}

async fn f96_at_the_deadline<F: BackendFactory>(
    factory: &F,
    last_ends_by_lease: bool,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(
        &fixture,
        Duration::ZERO,
        SHORT_TIMEOUT,
        Duration::from_secs(2),
    )
    .await?;
    let call_id = stopped.call_id();
    let second = stopped.second_attempt_claimed(&fixture).await?;
    fixture.clock().set(stopped.running.call.deadline())?;

    assert_eq!(
        backend.resolve(deadline_of(call_id)).await?,
        applied(
            call_moved(CallState::Running, CallState::Running, None),
            vec![attempt_moved(
                &second.attempt_ref,
                AttemptPhase::Running,
                AttemptPhase::Stopping,
                None
            )]
        ),
        "the deadline stops the current attempt, the older one is stopping already"
    );
    assert_eq!(
        backend
            .complete(&second.attempt_ref, AttemptResult::Cancelled, Next::Final)
            .await?,
        accepted(
            false,
            made_new(
                call_moved(CallState::Running, CallState::Running, None),
                vec![attempt_moved(
                    &second.attempt_ref,
                    AttemptPhase::Stopping,
                    AttemptPhase::Ended,
                    Some(cancelled_attempt())
                )]
            )
        ),
        "the current attempt ends first: the call keeps running for the older one"
    );
    assert_eq!(
        branch_of(backend, &call_id).await?.state,
        CallState::Running
    );
    let deadline_exceeded =
        call_outcome(call_id, OutcomeCode::DeadlineExceeded, Executed::Unknown, 2);
    if last_ends_by_lease {
        fixture
            .clock()
            .set(later(conformance_start(), ATTEMPT_LEASE_TTL))?;
        assert_eq!(
            backend.resolve(lost(&stopped.first(), Next::Final)).await?,
            applied(
                call_moved(
                    CallState::Running,
                    CallState::Completed,
                    Some(deadline_exceeded)
                ),
                vec![attempt_moved(
                    &stopped.first(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Ended,
                    Some(attempt_outcome(
                        OutcomeCode::ResponderLost,
                        Executed::Unknown
                    ))
                )]
            ),
            "the older attempt loses its lease last and completes the call"
        );
    } else {
        assert_eq!(
            backend
                .complete(&stopped.first(), AttemptResult::Cancelled, Next::Final)
                .await?,
            accepted(
                true,
                made_new(
                    call_moved(
                        CallState::Running,
                        CallState::Completed,
                        Some(deadline_exceeded)
                    ),
                    vec![attempt_moved(
                        &stopped.first(),
                        AttemptPhase::Stopping,
                        AttemptPhase::Ended,
                        Some(cancelled_attempt())
                    )]
                )
            ),
            "the older attempt acknowledges last and completes the call"
        );
    }
    Ok(())
}

fn keyed_call(call: &mut crate::types::NewCall) {
    call.quotas = vec![slots("per-client", "client-a", 1)];
}

/// What a call that has not finished holds: its Dedup Record in flight, a duplicate of it attached and its
/// concurrency slot taken.
async fn assert_holds<B: Backend>(
    backend: &super::FaultyBackend<B>,
    original: &crate::types::NewCall,
    what: &str,
) -> Result<(), ConformanceError> {
    assert_eq!(
        record(backend, &create()).await?.map(|record| record.state),
        Some(in_flight()),
        "{what}: the Dedup Record is in flight"
    );
    let duplicate = idempotent(backend.now().await?, "request-a");
    assert_eq!(
        backend.admit(duplicate).await?,
        attached(original, in_flight()),
        "{what}: a duplicate attaches to the call and starts no execution"
    );
    let (_, answer) = admit_under(backend, vec![slots("per-client", "client-a", 1)]).await?;
    assert_eq!(
        answer,
        throttled("per-client", Duration::ZERO),
        "{what}: the concurrency slot is held"
    );
    Ok(())
}

async fn assert_slot_is_free<B: Backend>(
    backend: &super::FaultyBackend<B>,
    what: &str,
) -> Result<(), ConformanceError> {
    let (_, answer) = admit_under(backend, vec![slots("per-client", "client-a", 1)]).await?;
    assert!(
        matches!(answer, Admission::Admitted { .. }),
        "{what}: the concurrency slot is free: {answer:?}"
    );
    Ok(())
}

pub(super) async fn keyed_timed_out<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<TimedOut, ConformanceError> {
    let mut call = idempotent(conformance_start(), "request-a");
    keyed_call(&mut call);
    timed_out_for_retry(
        fixture,
        call,
        Duration::ZERO,
        MINUTE,
        Duration::from_secs(2),
    )
    .await
}

pub async fn f101_a_non_winning_end_of_the_next_attempt_waits_for_the_stopping_one_which_can_still_win<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let (failure, _) = failed_attempt();
    let pending = |call_id: CallId| Outcome {
        detail: "boom".to_owned(),
        detail_code: "BOOM".to_owned(),
        ..call_outcome(call_id, OutcomeCode::ResponderFailed, Executed::Unknown, 2)
    };
    for first_wins in [true, false] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let stopped = keyed_timed_out(&fixture).await?;
        let call_id = stopped.call_id();
        let second = stopped.second_attempt_claimed(&fixture).await?;
        let original = stopped.running.call.clone();

        let (_, second_failed) = failed_attempt();
        assert_eq!(
            backend
                .complete(&second.attempt_ref, failure.clone(), Next::Final)
                .await?,
            accepted(
                false,
                made_new(
                    call_moved_admitted_at(
                        original.admitted_at(),
                        CallState::Running,
                        CallState::Running,
                        None
                    ),
                    vec![attempt_moved(
                        &second.attempt_ref,
                        AttemptPhase::Running,
                        AttemptPhase::Ended,
                        Some(second_failed)
                    )]
                )
            ),
            "attempt 2 failing for good while attempt 1 is live does not complete the call"
        );
        assert_eq!(
            standing(&branch_of(backend, &call_id).await?),
            (CallState::Running, 2, 1, 0, Some(pending(call_id)), None),
            "its outcome is the pending outcome"
        );
        assert_holds(backend, &original, "while attempt 1 is live").await?;
        assert_eq!(
            backend
                .progress(&[heartbeat(
                    &stopped.first(),
                    stopped.running.responder.node_id
                )])
                .await?,
            vec![AttemptState::CancelRequested {
                reason: "RESPONDER_FAILED".to_owned()
            }],
            "attempt 1 is still stopping and live, and was told the later reason"
        );

        if first_wins {
            assert!(matches!(
                backend
                    .complete(&stopped.first(), ok_result("late"), Next::Final)
                    .await?,
                Completion::Accepted { is_final: true, .. }
            ));
            assert_eq!(
                record_of(backend, &call_id).await?.outcome,
                Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 2)),
                "attempt 1 can still win: its OK is the result"
            );
            assert_eq!(
                record(backend, &create()).await?.map(|record| record.state),
                Some(crate::types::DedupRecordState::Completed { cached: true }),
                "the record completes with the cached result"
            );
        } else {
            assert!(matches!(
                backend
                    .complete(&stopped.first(), AttemptResult::Cancelled, Next::Final)
                    .await?,
                Completion::Accepted { is_final: true, .. }
            ));
            assert_eq!(
                record_of(backend, &call_id).await?.outcome,
                Some(pending(call_id)),
                "when attempt 1 ends without winning, the pending outcome is final"
            );
            assert_eq!(
                record(backend, &create()).await?,
                None,
                "and the record is released"
            );
        }
        assert_slot_is_free(backend, "once the call is complete").await?;
    }
    Ok(())
}

pub async fn f160_a_call_in_backoff_or_with_a_live_stopping_attempt_holds_its_slot_and_keeps_its_record_in_flight<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = idempotent(conformance_start(), "request-a");
    keyed_call(&mut call);
    let running = super::scenarios::run(&fixture, call.clone()).await?;
    backend
        .complete(
            &running.attempt(),
            app_error(true),
            Next::RetryAt(later(conformance_start(), Duration::from_secs(2))),
        )
        .await?;
    assert_holds(backend, &call, "a call in BACKOFF after an attempt").await?;
    assert!(matches!(
        backend
            .cancel(by_id(call.call_id), cancel_request())
            .await?,
        CancelResult::Finished { .. }
    ));
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "cancelling the call in BACKOFF releases its record"
    );
    assert_slot_is_free(backend, "cancelling the call in BACKOFF").await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = idempotent(conformance_start(), "request-a");
    keyed_call(&mut call);
    backend.admit(call.clone()).await?;
    backend
        .resolve(super::retrying::of_call(
            super::retrying::fail(OutcomeCode::NoResponders, ""),
            call.call_id,
            Next::RetryAt(later(conformance_start(), Duration::from_secs(2))),
        ))
        .await?;
    assert_holds(backend, &call, "a call in BACKOFF before any attempt").await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = keyed_timed_out(&fixture).await?;
    assert_holds(
        backend,
        &stopped.running.call,
        "a call in BACKOFF with a live stopping attempt",
    )
    .await?;
    stopped.second_attempt_claimed(&fixture).await?;
    assert_holds(
        backend,
        &stopped.running.call,
        "a call running its second attempt with the first still stopping",
    )
    .await?;
    Ok(())
}

pub async fn f162_a_pre_claim_failure_of_a_call_in_backoff_retries_again_or_waits_for_the_stopping_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f162_with_the_stopping_attempt_untouched(factory).await?;
    f162_ending_it_for_good_waits_for_the_stopping_attempt(factory).await
}

async fn f162_with_the_stopping_attempt_untouched<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    let node_id = stopped.running.responder.node_id;
    let again = later(stopped.retry_at, Duration::from_secs(3));
    stopped.set_clock_to(&fixture, stopped.retry_at)?;

    assert_eq!(
        backend
            .resolve(super::retrying::of_call(
                super::retrying::fail(OutcomeCode::NoResponders, ""),
                call_id,
                Next::RetryAt(again)
            ))
            .await?,
        applied(
            leading_to(
                call_moved(CallState::Backoff, CallState::Backoff, None),
                retrying_after(OutcomeCode::NoResponders, 3, again)
            ),
            Vec::new()
        ),
        "a RetryDue that finds no usable group retries again while attempt 1 is still stopping"
    );
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Backoff, 3, 2, 0, None, None),
        "the current attempt moved on to 3, two retries were counted, nothing is pending"
    );
    assert_eq!(
        backend
            .progress(&[heartbeat(&stopped.first(), node_id)])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: REASON.to_owned()
        }],
        "attempt 1 is untouched: stopping and live"
    );
    assert_eq!(claimed_of(backend, ExpiryKind::RetryDue).await?, Vec::new());
    fixture.clock().set(again)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        retry_due_of(call_id),
        "the RetryDue entry moved to the new time"
    );
    assert_eq!(
        backend
            .resolve(lost(
                &stopped.first(),
                redelivery_until(stopped.running.call.deadline())
            ))
            .await?,
        Transition::Stale,
        "attempt 1's lease has not ended yet"
    );
    fixture
        .clock()
        .set(later(stopped.retry_at, ATTEMPT_LEASE_TTL))?;
    assert!(matches!(
        backend.resolve(lost(&stopped.first(), Next::Final)).await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Backoff, 3, 2, 0, None, None),
        "the end of attempt 1 does not finalise or redeliver the call"
    );
    Ok(())
}

async fn f162_ending_it_for_good_waits_for_the_stopping_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = timed_out(&fixture, GRACE, MINUTE, Duration::from_secs(2)).await?;
    let call_id = stopped.call_id();
    let pending = call_outcome(call_id, OutcomeCode::NoResponders, Executed::Unknown, 1);

    assert_eq!(
        backend
            .resolve(super::retrying::of_call(
                super::retrying::fail(OutcomeCode::NoResponders, ""),
                call_id,
                Next::Final
            ))
            .await?,
        applied(
            call_moved(CallState::Backoff, CallState::Running, None),
            Vec::new()
        ),
        "a final failure of a call in BACKOFF with a live stopping attempt keeps the call running"
    );
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Running, 2, 1, 0, Some(pending.clone()), None),
        "it is the pending outcome"
    );
    assert_eq!(
        entries_due_for(
            &fixture,
            call_id,
            later(conformance_start(), Duration::from_secs(40))
        )
        .await?
        .into_iter()
        .map(|(kind, _)| kind)
        .collect::<Vec<_>>(),
        vec![ExpiryKind::AttemptLease, ExpiryKind::StopGrace],
        "the RetryDue entry is gone"
    );
    assert!(matches!(
        backend
            .complete(&stopped.first(), AttemptResult::Cancelled, Next::Final)
            .await?,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(pending),
        "the call completes with it when the attempt ends"
    );
    Ok(())
}

pub async fn f163_a_continuation_time_beyond_the_backend_time_range_is_invalid_and_changes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let beyond = ostrel_values::Ts::try_from((1_i64 << 53) + 1).map_err(|_negative| {
        ConformanceError::Setup {
            what: "a time past the range is a time",
        }
    })?;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    let running = super::retrying::run_leased(&fixture, call, super::retrying::SHORT_LEASE).await?;
    let lease_ends = later(conformance_start(), super::retrying::SHORT_LEASE);
    fixture.clock().set(lease_ends)?;
    let before = record_of(backend, &running.call_id()).await?;

    for next in [Next::RetryAt(beyond), redelivery_until(beyond)] {
        let completed = backend
            .complete(&running.attempt(), app_error(true), next.clone())
            .await;
        assert!(
            matches!(completed, Err(crate::BackendError::Invalid { .. })),
            "complete with {next:?} is invalid: {completed:?}"
        );
        let resolved = backend
            .resolve(lost(&running.attempt(), next.clone()))
            .await;
        assert!(
            matches!(resolved, Err(crate::BackendError::Invalid { .. })),
            "resolve with {next:?} is invalid: {resolved:?}"
        );
    }
    let stopped = backend
        .resolve(super::retrying::timed_out(
            &running.attempt(),
            Next::StopAndRetryAt(beyond),
        ))
        .await;
    assert!(
        matches!(stopped, Err(crate::BackendError::Invalid { .. })),
        "StopAndRetryAt beyond the range is invalid: {stopped:?}"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        before,
        "nothing changed"
    );
    Ok(())
}

pub async fn f217_a_cancel_of_a_call_that_holds_the_end_of_another_attempt_as_pending_records_the_cancel_and_keeps_that_outcome<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let (failure, _) = failed_attempt();
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let stopped = keyed_timed_out(&fixture).await?;
    let call_id = stopped.call_id();
    let second = stopped.second_attempt_claimed(&fixture).await?;
    backend
        .complete(&second.attempt_ref, failure, Next::Final)
        .await?;
    let held = branch_of(backend, &call_id).await?.pending_outcome;
    assert_eq!(
        held.as_ref().map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::ResponderFailed)),
        "the end of attempt 2 is the pending outcome while attempt 1 stops"
    );

    assert!(
        matches!(
            backend.cancel(by_id(call_id), cancel_request()).await?,
            CancelResult::Stopping { .. }
        ),
        "the call is running on, its attempt 1 stopping"
    );

    let record = record_of(backend, &call_id).await?;
    assert!(
        record.cancel.is_some(),
        "the cancel is recorded on the call"
    );
    assert_eq!(
        record
            .branches
            .into_iter()
            .map(|branch| branch.pending_outcome)
            .collect::<Vec<_>>(),
        vec![held],
        "the first pending outcome wins: a cancel does not replace the end of another attempt"
    );
    Ok(())
}
