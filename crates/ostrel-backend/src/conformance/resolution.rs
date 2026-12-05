use std::time::Duration;

use ostrel_proto::identifiers::{AttemptRef, CallId, NodeId, Ts};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::events::{await_event, next_event};
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, earlier, group, later, new_call, op, registration, session,
    unicast_attempt,
};
use super::scenarios::{
    CallOutcome, GROUP, Running, attempt_outcome, call_outcome, call_with_stop_grace,
    call_with_timers, completed_record, decided, entries_due_for, long_after_deadline, ok_result,
    queue, record_of, run, stopping_record, with_detail_code,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    AttemptProgress, AttemptResult, AttemptState, CallState, Channel, Completion, Event,
    ExpiryKind, ExpirySubject, NewCall, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use crate::{Backend, BackendError};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const STOP_GRACE: Duration = Duration::from_secs(5);
/// A deadline that comes while a sample attempt's lease is still running.
const SHORT_TIMEOUT: Duration = Duration::from_secs(10);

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

fn deadline_of(call_id: CallId) -> Resolve {
    of_call(ResolveReason::Deadline, call_id, Next::Final)
}

fn stop(code: OutcomeCode, detail_code: &str) -> Next {
    Next::Stop {
        pending_outcome: decided(code, detail_code),
    }
}

fn fail(code: OutcomeCode, detail_code: &str) -> ResolveReason {
    ResolveReason::Fail {
        outcome: decided(code, detail_code),
    }
}

fn heartbeat(attempt: &AttemptRef, node_id: NodeId) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: attempt.clone(),
        session_id: session("responder-session"),
        node_id,
        lease_ttl: ATTEMPT_LEASE_TTL,
        progress: None,
    }
}

fn create() -> ostrel_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

/// A call admitted at the start whose deadline comes [`SHORT_TIMEOUT`] later, with `stop_grace` stored on it.
async fn short_call<B: Backend>(
    backend: &FaultyBackend<B>,
    stop_grace: Duration,
) -> Result<NewCall, ConformanceError> {
    let call = call_with_stop_grace(backend, &create(), stop_grace).await?;
    Ok(NewCall {
        deadline: later(conformance_start(), SHORT_TIMEOUT),
        ..call
    })
}

/// Asserts that every resolution is invalid and changes nothing of the running call.
async fn assert_all_invalid<B: Backend>(
    backend: &FaultyBackend<B>,
    running: &Running,
    resolutions: Vec<(&str, Resolve)>,
) -> Result<(), ConformanceError> {
    let unchanged = record_of(backend, &running.call_id()).await?;
    for (what, resolve) in resolutions {
        let rejected = backend.resolve(resolve).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        unchanged,
        "invalid resolutions change nothing"
    );
    Ok(())
}

pub async fn f40_a_resolution_whose_target_has_moved_on_is_stale<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_timers(backend, &create(), Some(20_000), Some(10_000)).await?;
    let running = run(&fixture, call).await?;
    let attempt = running.attempt();
    let never_dispatched = unicast_attempt(running.call_id(), 2);
    let drained = || fail(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT");
    let stale = [
        (
            "a lost lease before the lease ends",
            of_attempt(ResolveReason::AttemptLost, &attempt, Next::Final),
        ),
        (
            "an attempt timeout before it comes",
            of_attempt(
                ResolveReason::AttemptTimedOut,
                &attempt,
                stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
            ),
        ),
        (
            "a missed progress report before the progress interval passed",
            of_attempt(
                ResolveReason::ProgressMissed,
                &attempt,
                stop(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
            ),
        ),
        (
            "an ended stop grace of an attempt that is not stopping",
            of_attempt(ResolveReason::StopGraceExpired, &attempt, Next::Final),
        ),
        (
            "the call deadline before it comes",
            deadline_of(running.call_id()),
        ),
        (
            "a lost lease of an attempt never dispatched",
            of_attempt(ResolveReason::AttemptLost, &never_dispatched, Next::Final),
        ),
        (
            "a failure of an attempt never dispatched",
            of_attempt(drained(), &never_dispatched, Next::Final),
        ),
        (
            "a lost lease of an attempt of an unknown call",
            of_attempt(
                ResolveReason::AttemptLost,
                &unicast_attempt(CallId::generate(), 1),
                Next::Final,
            ),
        ),
        (
            "a failure of an unknown call",
            of_call(drained(), CallId::generate(), Next::Final),
        ),
    ];
    let unchanged = record_of(backend, &running.call_id()).await?;
    fixture.clock().set(earlier(
        later(conformance_start(), Duration::from_secs(10)),
        ONE_MICROSECOND,
    ))?;
    for (what, resolve) in &stale {
        assert_eq!(
            backend.resolve(resolve.clone()).await?,
            Transition::Stale,
            "{what} is stale"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        unchanged,
        "stale resolutions change nothing"
    );

    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    let completed = record_of(backend, &running.call_id()).await?;
    fixture.clock().set(long_after_deadline(&running.call))?;
    let of_the_call = (
        "a failure of the call",
        of_call(drained(), running.call_id(), Next::Final),
    );
    for (what, resolve) in stale.into_iter().chain([of_the_call]) {
        assert_eq!(
            backend.resolve(resolve).await?,
            Transition::Stale,
            "once the call is completed, {what} is stale whenever it comes"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed,
        "stale resolutions leave the completed call as it is"
    );
    Ok(())
}

pub async fn f78_a_stopping_attempt_ends_by_its_result_a_cancel_ack_its_lease_or_its_stop_grace<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let ok = |call_id| call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 1);
    let deadline_exceeded =
        |call_id| call_outcome(call_id, OutcomeCode::DeadlineExceeded, Executed::Unknown, 1);
    let ends: [(&str, StoppingEnd, Outcome, CallOutcome); 4] = [
        (
            "a late OK",
            StoppingEnd::Result(ok_result("late")),
            attempt_outcome(OutcomeCode::Ok, Executed::Yes),
            ok,
        ),
        (
            "a cancel acknowledged",
            StoppingEnd::Result(AttemptResult::Cancelled),
            attempt_outcome(OutcomeCode::Cancelled, Executed::Unknown),
            deadline_exceeded,
        ),
        (
            "a lost lease",
            StoppingEnd::LeaseLost,
            attempt_outcome(OutcomeCode::ResponderLost, Executed::Unknown),
            deadline_exceeded,
        ),
        (
            "its stop grace ending",
            StoppingEnd::StopGrace,
            attempt_outcome(OutcomeCode::DeadlineExceeded, Executed::Unknown),
            deadline_exceeded,
        ),
    ];
    for (what, end, attempt_ended, call_ended) in ends {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(&fixture, short_call(backend, STOP_GRACE).await?).await?;
        fixture.clock().set(running.call.deadline)?;
        backend.resolve(deadline_of(running.call_id())).await?;
        let stopping = record_of(backend, &running.call_id()).await?;

        let ended_at = end
            .apply(&fixture, &running.attempt(), running.call.deadline)
            .await?;

        assert_eq!(
            record_of(backend, &running.call_id()).await?,
            completed_record(
                &stopping,
                &call_ended(running.call_id()),
                &attempt_ended,
                ended_at
            ),
            "{what} ends the stopping attempt and completes the call"
        );
    }
    Ok(())
}

/// How a test ends an attempt that is stopping since `stopped_at`.
enum StoppingEnd {
    Result(AttemptResult),
    LeaseLost,
    StopGrace,
}

impl StoppingEnd {
    /// Returns when the attempt ended.
    async fn apply<B: Backend>(
        self,
        fixture: &ConformanceFixture<B>,
        attempt: &AttemptRef,
        stopped_at: Ts,
    ) -> Result<Ts, ConformanceError> {
        let backend = fixture.backend();
        match self {
            Self::Result(result) => {
                assert!(
                    matches!(
                        backend.complete(attempt, result, Next::Final).await?,
                        Completion::Accepted { is_final: true, .. }
                    ),
                    "the stopping attempt's result is accepted as final"
                );
                Ok(stopped_at)
            }
            Self::LeaseLost => {
                let lease_ends = later(conformance_start(), ATTEMPT_LEASE_TTL);
                fixture.clock().set(lease_ends)?;
                let lost = of_attempt(ResolveReason::AttemptLost, attempt, Next::Final);
                assert!(matches!(
                    backend.resolve(lost).await?,
                    Transition::Applied(_)
                ));
                Ok(lease_ends)
            }
            Self::StopGrace => {
                let grace_ends = later(stopped_at, STOP_GRACE);
                let grace_ended = of_attempt(ResolveReason::StopGraceExpired, attempt, Next::Final);
                fixture.clock().set(earlier(grace_ends, ONE_MICROSECOND))?;
                assert_eq!(
                    backend.resolve(grace_ended.clone()).await?,
                    Transition::Stale,
                    "the stop grace has not ended yet"
                );
                fixture.clock().set(grace_ends)?;
                assert!(matches!(
                    backend.resolve(grace_ended).await?,
                    Transition::Applied(_)
                ));
                Ok(grace_ends)
            }
        }
    }
}

pub async fn f120_an_attempt_or_progress_timeout_without_retry_stops_the_attempt_with_a_pending_outcome<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    missing_progress_stops_the_attempt_until_its_stop_grace(factory).await?;
    an_attempt_timeout_stops_the_attempt_without_a_stop_grace(factory).await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(backend, &create(), Some(20_000), Some(10_000)).await?,
    )
    .await?;
    let attempt = running.attempt();
    let progress_stop = |code| of_attempt(ResolveReason::ProgressMissed, &attempt, stop(code, ""));
    assert_all_invalid(
        backend,
        &running,
        vec![
            (
                "an attempt timeout that ends the attempt",
                of_attempt(ResolveReason::AttemptTimedOut, &attempt, Next::Final),
            ),
            (
                "a missed progress report that ends the attempt",
                of_attempt(ResolveReason::ProgressMissed, &attempt, Next::Final),
            ),
            ("a stop pending OK", progress_stop(OutcomeCode::Ok)),
            (
                "a stop pending a declared error",
                progress_stop(OutcomeCode::AppError),
            ),
            (
                "a stop pending no outcome",
                progress_stop(OutcomeCode::Unspecified),
            ),
            (
                "a lost lease that keeps the attempt live",
                of_attempt(
                    ResolveReason::AttemptLost,
                    &attempt,
                    stop(OutcomeCode::ResponderLost, ""),
                ),
            ),
            (
                "an ended stop grace that keeps the attempt live",
                of_attempt(
                    ResolveReason::StopGraceExpired,
                    &attempt,
                    stop(OutcomeCode::DeadlineExceeded, ""),
                ),
            ),
            (
                "a call deadline with a pending outcome of the core's",
                of_call(
                    ResolveReason::Deadline,
                    running.call_id(),
                    stop(OutcomeCode::DeadlineExceeded, ""),
                ),
            ),
            (
                "an attempt timeout of a call",
                of_call(
                    ResolveReason::AttemptTimedOut,
                    running.call_id(),
                    stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
                ),
            ),
            (
                "a call deadline of an attempt",
                of_attempt(ResolveReason::Deadline, &attempt, Next::Final),
            ),
        ],
    )
    .await
}

async fn missing_progress_stops_the_attempt_until_its_stop_grace<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = call_with_timers(backend, &create(), Some(20_000), Some(10_000)).await?;
    call.record.stop_grace_ms = 5_000;
    let running = run(&fixture, call).await?;
    let attempt = running.attempt();
    let before = record_of(backend, &running.call_id()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    let missed_at = later(conformance_start(), Duration::from_secs(10));
    fixture.clock().set(missed_at)?;

    let missed = of_attempt(
        ResolveReason::ProgressMissed,
        &attempt,
        stop(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
    );
    assert!(matches!(
        backend.resolve(missed).await?,
        Transition::Applied(_)
    ));
    let pending = with_detail_code(
        call_outcome(
            running.call_id(),
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            1,
        ),
        "PROGRESS_TIMEOUT",
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&before, &pending, "PROGRESS_TIMEOUT", missed_at),
        "the call keeps running with the pending outcome while its attempt is stopping"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: "PROGRESS_TIMEOUT".to_owned(),
        },
        "the responder's node is told to cancel the attempt"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Running,
        },
        "the pending outcome is published on the call's channel"
    );
    let grace_ends = later(missed_at, STOP_GRACE);
    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            earlier(grace_ends, ONE_MICROSECOND)
        )
        .await?,
        Vec::new(),
        "nothing of the attempt is due before its stop grace ends"
    );
    assert_eq!(
        entries_due_for(&fixture, running.call_id(), grace_ends).await?,
        vec![(
            ExpiryKind::StopGrace,
            ExpirySubject::Attempt(attempt.clone())
        )],
        "the stop grace is due stop_grace after the stop"
    );
    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(20)))?;
    let timed_out = of_attempt(
        ResolveReason::AttemptTimedOut,
        &attempt,
        stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
    );
    assert_eq!(
        backend.resolve(timed_out).await?,
        Transition::Stale,
        "a stopping attempt no longer times out"
    );
    let lease_ends = later(conformance_start(), ATTEMPT_LEASE_TTL);
    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            earlier(lease_ends, ONE_MICROSECOND)
        )
        .await?,
        Vec::new(),
        "stopping removed the attempt's AttemptTimeout and Progress entries"
    );
    Ok(())
}

async fn an_attempt_timeout_stops_the_attempt_without_a_stop_grace<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(backend, &create(), Some(20_000), None).await?,
    )
    .await?;
    let before = record_of(backend, &running.call_id()).await?;
    let timed_out_at = later(conformance_start(), Duration::from_secs(20));
    let timeout = of_attempt(
        ResolveReason::AttemptTimedOut,
        &running.attempt(),
        stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
    );

    fixture
        .clock()
        .set(earlier(timed_out_at, ONE_MICROSECOND))?;
    assert_eq!(
        backend.resolve(timeout.clone()).await?,
        Transition::Stale,
        "the attempt has not timed out yet"
    );
    fixture.clock().set(timed_out_at)?;
    assert!(matches!(
        backend.resolve(timeout).await?,
        Transition::Applied(_)
    ));

    let pending = with_detail_code(
        call_outcome(
            running.call_id(),
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            1,
        ),
        "ATTEMPT_TIMEOUT",
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&before, &pending, "ATTEMPT_TIMEOUT", timed_out_at),
        "an AT_MOST_ONCE attempt timeout stops the attempt with DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT pending"
    );
    let lease_ends = later(conformance_start(), ATTEMPT_LEASE_TTL);
    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            earlier(lease_ends, ONE_MICROSECOND)
        )
        .await?,
        Vec::new(),
        "without a stop grace no StopGrace entry is scheduled"
    );
    Ok(())
}

#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
pub async fn f121_the_deadline_of_a_running_call_stops_its_attempt_with_deadline_exceeded_pending<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = short_call(backend, Duration::ZERO).await?;
    let policy = call
        .record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot");
    policy.attempt_timeout_ms = Some(20_000);
    policy.progress_interval_ms = Some(15_000);
    let running = run(&fixture, call).await?;
    let attempt = running.attempt();
    let before = record_of(backend, &running.call_id()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    let deadline = running.call.deadline;
    fixture.clock().set(deadline)?;

    assert!(
        matches!(
            backend.resolve(deadline_of(running.call_id())).await?,
            Transition::Applied(_)
        ),
        "the deadline has come"
    );
    let pending = call_outcome(
        running.call_id(),
        OutcomeCode::DeadlineExceeded,
        Executed::Unknown,
        1,
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&before, &pending, "DEADLINE", deadline),
        "the call keeps running with DEADLINE_EXCEEDED pending while its attempt stops"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: "DEADLINE".to_owned(),
        },
        "the responder's node is told to cancel the attempt"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Running,
        },
        "the pending outcome is published on the call's channel"
    );
    assert_eq!(
        backend.resolve(deadline_of(running.call_id())).await?,
        Transition::Stale,
        "the deadline is applied once"
    );
    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, running.responder.node_id)])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: "DEADLINE".to_owned(),
        }],
        "every heartbeat of the stopping attempt asks for the cancel"
    );
    the_stopped_attempt_keeps_only_its_lease_and_ends_the_call(
        &fixture,
        &running,
        later(deadline, ATTEMPT_LEASE_TTL),
        &pending,
    )
    .await
}

async fn the_stopped_attempt_keeps_only_its_lease_and_ends_the_call<B: Backend>(
    fixture: &ConformanceFixture<B>,
    running: &Running,
    lease_ends: Ts,
    pending: &Outcome,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let attempt = running.attempt();
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    assert_eq!(
        entries_due_for(
            fixture,
            running.call_id(),
            earlier(lease_ends, ONE_MICROSECOND)
        )
        .await?,
        Vec::new(),
        "the deadline removed the AttemptTimeout, Progress and CallDeadline entries and, without a stop \
         grace, scheduled no StopGrace"
    );
    assert_eq!(
        entries_due_for(fixture, running.call_id(), lease_ends).await?,
        vec![(
            ExpiryKind::AttemptLease,
            ExpirySubject::Attempt(attempt.clone())
        )],
        "the stopping attempt keeps its lease"
    );
    let lost = of_attempt(ResolveReason::AttemptLost, &attempt, Next::Final);
    assert!(matches!(
        backend.resolve(lost).await?,
        Transition::Applied(_)
    ));
    await_event(
        &mut call_events,
        &Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Completed,
        },
    )
    .await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(pending.clone()),
        "when the attempt ends, the pending outcome becomes final"
    );
    Ok(())
}

pub async fn f122_a_failure_the_core_decides_completes_the_call_or_ends_the_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_failure_completes_an_admitted_call(factory).await?;
    a_failure_completes_a_queued_call_and_deletes_its_invocation(factory).await?;
    a_failure_ends_a_running_attempt_and_its_call(factory).await?;
    a_failure_of_a_running_call_becomes_its_pending_outcome(factory).await
}

async fn a_failure_completes_an_admitted_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let admitted = new_call(&create(), conformance_start());
    backend.admit(admitted.clone()).await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(admitted.call_id)])
        .await?;
    let no_responders = Outcome {
        code: OutcomeCode::NoResponders.into(),
        executed: Executed::Yes.into(),
        attempts: 7,
        call_id: "c_not_this_call".to_owned(),
        detail: "no live registration".to_owned(),
        ..Outcome::default()
    };
    let failure = ResolveReason::Fail {
        outcome: no_responders,
    };

    assert!(matches!(
        backend
            .resolve(of_call(failure, admitted.call_id, Next::Final))
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        record_of(backend, &admitted.call_id).await?.outcome,
        Some(Outcome {
            detail: "no live registration".to_owned(),
            ..call_outcome(admitted.call_id, OutcomeCode::NoResponders, Executed::No, 0)
        }),
        "an admitted call completes with the core's outcome; the Backend records its id, attempts and executed"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: admitted.call_id,
            state: CallState::Completed,
        }
    );
    assert_eq!(
        entries_due_for(&fixture, admitted.call_id, long_after_deadline(&admitted)).await?,
        Vec::new(),
        "the completed call has no Dispatch or CallDeadline entry left"
    );
    Ok(())
}

async fn a_failure_completes_a_queued_call_and_deletes_its_invocation<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let queued = new_call(&create(), conformance_start());
    queue(backend, &queued).await?;
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &group(GROUP),
        &[create()],
    );
    backend.register(responder.clone()).await?;

    let overloaded = fail(OutcomeCode::Overloaded, "");
    assert!(matches!(
        backend
            .resolve(of_call(overloaded, queued.call_id, Next::Final))
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        record_of(backend, &queued.call_id).await?.outcome,
        Some(call_outcome(
            queued.call_id,
            OutcomeCode::Overloaded,
            Executed::No,
            1
        )),
        "a queued call completes after its unclaimed attempt"
    );
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-1", 10))
            .await?,
        Vec::new(),
        "its invocation was deleted"
    );
    assert_eq!(
        entries_due_for(&fixture, queued.call_id, long_after_deadline(&queued)).await?,
        Vec::new(),
        "and its Queue and CallDeadline entries"
    );
    Ok(())
}

async fn a_failure_ends_a_running_attempt_and_its_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let before = record_of(backend, &running.call_id()).await?;

    let drained = fail(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT");
    assert!(matches!(
        backend
            .resolve(of_attempt(drained, &running.attempt(), Next::Final))
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed_record(
            &before,
            &with_detail_code(
                call_outcome(
                    running.call_id(),
                    OutcomeCode::ResponderFailed,
                    Executed::Unknown,
                    1
                ),
                "DRAIN_TIMEOUT"
            ),
            &with_detail_code(
                attempt_outcome(OutcomeCode::ResponderFailed, Executed::Unknown),
                "DRAIN_TIMEOUT"
            ),
            conformance_start()
        ),
        "a failed attempt ends with the outcome, and so does its call"
    );
    Ok(())
}

async fn a_failure_of_a_running_call_becomes_its_pending_outcome<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let before = record_of(backend, &running.call_id()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let failed_at = fixture.clock().advance(Duration::from_secs(1))?;

    let key_unavailable = fail(OutcomeCode::Internal, "KEY_UNAVAILABLE");
    assert!(matches!(
        backend
            .resolve(of_call(key_unavailable, running.call_id(), Next::Final))
            .await?,
        Transition::Applied(_)
    ));
    let pending = with_detail_code(
        call_outcome(
            running.call_id(),
            OutcomeCode::Internal,
            Executed::Unknown,
            1,
        ),
        "KEY_UNAVAILABLE",
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&before, &pending, "INTERNAL", failed_at),
        "a failure of a call with a live attempt becomes its pending outcome and stops the attempt"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: running.attempt(),
            reason: "INTERNAL".to_owned(),
        }
    );

    let attempt = running.attempt();
    let with_code = |code: i32| {
        of_attempt(
            ResolveReason::Fail {
                outcome: Outcome {
                    code,
                    ..Outcome::default()
                },
            },
            &attempt,
            Next::Final,
        )
    };
    assert_all_invalid(
        backend,
        &running,
        vec![
            ("a failure with an OK", with_code(OutcomeCode::Ok.into())),
            (
                "a failure with a declared error",
                with_code(OutcomeCode::AppError.into()),
            ),
            (
                "a failure with no outcome",
                with_code(OutcomeCode::Unspecified.into()),
            ),
            ("a failure with an unknown outcome code", with_code(99)),
            (
                "a failure that keeps the attempt live",
                of_attempt(
                    fail(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT"),
                    &attempt,
                    stop(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT"),
                ),
            ),
        ],
    )
    .await
}
