use std::time::Duration;

use ostrel_proto::identifiers::{AttemptRef, CallId, NodeId, OpId};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::events::{await_event, next_event};
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, earlier, group, later, new_call, op, registration, session,
};
use super::scenarios::{
    GROUP, attempt_outcome, call_outcome, call_with_stop_grace, call_with_timers, completed_record,
    decided, entries_due_for, long_after_deadline, ok_result, queue, record_of, run,
    stopping_record, with_detail_code,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    AttemptProgress, AttemptResult, AttemptState, CallRecord, CallSelector, CallState, CancelMark,
    CancelRequest, CancelResult, Channel, Completion, Event, ExpiryKind, ExpirySubject, NewCall,
    Next, Resolve, ResolveReason, ResolveTarget, StoppingMark, Transition,
};
use crate::{Backend, BackendError};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const STOP_GRACE: Duration = Duration::from_secs(5);
const REASON: &str = "caller gave up";

fn cancel_request(reason: &str) -> CancelRequest {
    CancelRequest {
        reason: reason.to_owned(),
        by: "client-a".to_owned(),
    }
}

fn by_id(call_id: CallId) -> CallSelector {
    CallSelector::CallId(call_id)
}

pub(super) fn of_attempt(reason: ResolveReason, attempt: &AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    }
}

fn deadline_of(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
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

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn cancelled(call_id: CallId, executed: Executed, attempts: u32) -> Outcome {
    call_outcome(call_id, OutcomeCode::Cancelled, executed, attempts)
}

pub async fn f45_cancelling_an_unclaimed_call_completes_it_cancelled_without_executing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let create = op("acme.orders.v1.Orders/Create");
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let admitted = new_call(&create, conformance_start());
    backend.admit(admitted.clone()).await?;
    let queued = new_call(&create, conformance_start());
    queue(backend, &queued).await?;
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create),
    );
    backend.register(responder.clone()).await?;
    let mut call_events = backend
        .subscribe(&[
            Channel::Call(admitted.call_id),
            Channel::Call(queued.call_id),
        ])
        .await?;
    let cancelled_at = fixture.clock().advance(Duration::from_secs(1))?;

    for (what, call, attempts) in [
        ("an admitted call", &admitted, 0),
        ("a queued call", &queued, 1),
    ] {
        let outcome = cancelled(call.call_id, Executed::No, attempts);
        assert!(
            matches!(backend
                .cancel(by_id(call.call_id), cancel_request(REASON))
                .await?, CancelResult::Finished { call_id: finished, outcome: result, .. } if finished == call.call_id && result == outcome),
            "cancelling {what} finishes it"
        );
        let record = record_of(backend, &call.call_id).await?;
        assert_eq!(
            (
                record.state,
                record.outcome,
                record.cancel,
                record
                    .branches
                    .iter()
                    .map(|branch| (branch.state, branch.outcome.clone(), branch.attempts.len()))
                    .collect::<Vec<_>>()
            ),
            (
                CallState::Completed,
                Some(outcome.clone()),
                Some(CancelMark {
                    requested_at: cancelled_at,
                    reason: REASON.to_owned(),
                    by: "client-a".to_owned(),
                }),
                vec![(CallState::Completed, Some(outcome), 0)]
            ),
            "{what} completes CANCELLED, executed NO, with the cancel recorded"
        );
        assert_eq!(
            next_event(&mut call_events).await?,
            Event::CallChanged {
                call_id: call.call_id,
                state: CallState::Completed,
            }
        );
    }
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-1", 10))
            .await?,
        Vec::new(),
        "the queued invocation was deleted"
    );
    for call in [&admitted, &queued] {
        assert_eq!(
            entries_due_for(&fixture, call.call_id, long_after_deadline(call)).await?,
            Vec::new(),
            "no Dispatch, Queue or CallDeadline entry is left"
        );
    }
    Ok(())
}

pub async fn f46_cancelling_a_running_call_stops_its_attempt_and_tells_the_attempts_node<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(
            backend,
            &op("acme.orders.v1.Orders/Create"),
            Some(20_000),
            Some(10_000),
        )
        .await?,
    )
    .await?;
    let attempt = running.attempt();
    let before = record_of(backend, &running.call_id()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    let cancelled_at = fixture.clock().advance(Duration::from_secs(1))?;

    assert!(matches!(backend
            .cancel(by_id(running.call_id()), cancel_request(REASON))
            .await?, CancelResult::Stopping { call_id, .. } if call_id == running.call_id()));
    let pending = cancelled(running.call_id(), Executed::Unknown, 1);
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        CallRecord {
            cancel: Some(CancelMark {
                requested_at: cancelled_at,
                reason: REASON.to_owned(),
                by: "client-a".to_owned(),
            }),
            ..stopping_record(&before, &pending, REASON, cancelled_at)
        },
        "the call keeps running with the cancel recorded and its attempt stopping with CANCELLED pending"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: REASON.to_owned(),
        },
        "the node holding the attempt is told to cancel it"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Running,
        },
        "the cancel is published on the call's channel"
    );
    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, running.responder.node_id)])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: REASON.to_owned(),
        }],
        "every heartbeat asks for the cancel"
    );
    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            earlier(later(cancelled_at, ATTEMPT_LEASE_TTL), ONE_MICROSECOND)
        )
        .await?,
        Vec::new(),
        "the stopping attempt's AttemptTimeout and Progress entries are removed"
    );
    Ok(())
}

pub async fn f47_cancelling_a_finished_call_changes_nothing_and_returns_its_outcome<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    backend
        .complete(&running.attempt(), ok_result("done"), Next::Final)
        .await?;
    let completed = record_of(backend, &running.call_id()).await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;

    assert!(
        matches!(backend
            .cancel(by_id(running.call_id()), cancel_request(REASON))
            .await?, CancelResult::Finished { call_id, outcome, .. } if call_id == running.call_id() && outcome == call_outcome(running.call_id(), OutcomeCode::Ok, Executed::Yes, 1)),
        "a completed call keeps its outcome"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed,
        "and its record, without a cancel"
    );

    let queued = new_call(&create, conformance_start());
    queue(backend, &queued).await?;
    let first = backend
        .cancel(by_id(queued.call_id), cancel_request(REASON))
        .await?;
    let cancelled_record = record_of(backend, &queued.call_id).await?;
    fixture.clock().advance(Duration::from_secs(1))?;
    let again = backend
        .cancel(by_id(queued.call_id), cancel_request("again"))
        .await?;
    assert!(
        matches!(
            (&first, &again),
            (
                CancelResult::Finished { call_id: first_call, outcome: first_outcome, .. },
                CancelResult::Finished { call_id: again_call, outcome: again_outcome, .. },
            ) if first_call == again_call && first_outcome == again_outcome
        ),
        "cancelling a cancelled call again returns the same outcome: {first:?}, {again:?}"
    );
    assert_eq!(
        record_of(backend, &queued.call_id).await?,
        cancelled_record,
        "and keeps the first cancel"
    );
    assert_eq!(
        backend
            .cancel(by_id(CallId::generate()), cancel_request(REASON))
            .await?,
        CancelResult::NotFound,
        "an unknown call is not found"
    );
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            std::future::poll_fn(|cx| call_events.as_mut().poll_next(cx))
        )
        .await
        .is_err(),
        "cancelling the completed call published nothing"
    );
    Ok(())
}

pub async fn f89_an_ignored_cancel_ends_at_the_stop_grace_when_configured_and_never_otherwise<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    an_acknowledged_cancel_completes_the_call_cancelled(factory).await?;
    an_ignored_cancel_completes_the_call_when_its_stop_grace_ends(factory).await?;
    an_ignored_cancel_without_a_stop_grace_never_ends(factory).await
}

async fn an_acknowledged_cancel_completes_the_call_cancelled<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    backend
        .cancel(by_id(running.call_id()), cancel_request(REASON))
        .await?;
    let stopping = record_of(backend, &running.call_id()).await?;

    assert!(
        matches!(
            backend
                .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
                .await?,
            Completion::Accepted { is_final: true, .. }
        ),
        "the responder acknowledges the cancel"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed_record(
            &stopping,
            &cancelled(running.call_id(), Executed::Unknown, 1),
            &attempt_outcome(OutcomeCode::Cancelled, Executed::Unknown),
            conformance_start()
        ),
        "an acknowledged cancel completes the call CANCELLED, executed UNKNOWN"
    );
    Ok(())
}

async fn an_ignored_cancel_completes_the_call_when_its_stop_grace_ends<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_stop_grace(backend, &create(), STOP_GRACE).await?;
    let running = run(&fixture, call).await?;
    let cancelled_at = fixture.clock().advance(Duration::from_secs(1))?;
    backend
        .cancel(by_id(running.call_id()), cancel_request(REASON))
        .await?;
    let grace_ends = later(cancelled_at, STOP_GRACE);
    let grace_ended = of_attempt(
        ResolveReason::StopGraceExpired,
        &running.attempt(),
        Next::Final,
    );

    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            earlier(grace_ends, ONE_MICROSECOND)
        )
        .await?,
        Vec::new()
    );
    assert_eq!(
        backend.resolve(grace_ended.clone()).await?,
        Transition::Stale,
        "the stop grace has not ended"
    );
    assert_eq!(
        entries_due_for(&fixture, running.call_id(), grace_ends).await?,
        vec![(
            ExpiryKind::StopGrace,
            ExpirySubject::Attempt(running.attempt())
        )],
        "the StopGrace entry is due stop_grace after the cancel"
    );
    assert!(matches!(
        backend.resolve(grace_ended).await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(cancelled(running.call_id(), Executed::Unknown, 1)),
        "an ignored cancel completes the call when the stop grace ends"
    );
    Ok(())
}

async fn an_ignored_cancel_without_a_stop_grace_never_ends<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    backend
        .cancel(by_id(running.call_id()), cancel_request(REASON))
        .await?;
    let much_later = earlier(running.invocation.lease_expires_at, ONE_MICROSECOND);

    assert_eq!(
        entries_due_for(&fixture, running.call_id(), much_later).await?,
        Vec::new(),
        "without a stop grace no StopGrace entry is scheduled"
    );
    assert_eq!(
        backend
            .resolve(of_attempt(
                ResolveReason::StopGraceExpired,
                &running.attempt(),
                Next::Final
            ))
            .await?,
        Transition::Stale,
        "without a stop grace it never ends"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.state,
        CallState::Running,
        "the call keeps running while its handler ignores the cancel"
    );
    Ok(())
}

/// `call` with its deadline 10 s after the start, while a sample attempt's lease still runs.
fn short(call: NewCall) -> NewCall {
    NewCall {
        deadline: later(conformance_start(), Duration::from_secs(10)),
        ..call
    }
}

pub async fn f102_the_first_pending_outcome_wins_except_that_a_cancel_replaces_a_timeout<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_cancel_after_the_deadline_keeps_deadline_exceeded(factory).await?;
    the_deadline_after_a_cancel_keeps_cancelled(factory).await?;
    for (what, reason, pending) in [
        (
            "an attempt timeout",
            ResolveReason::AttemptTimedOut,
            decided(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
        ),
        (
            "a missed progress report",
            ResolveReason::ProgressMissed,
            decided(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
        ),
    ] {
        a_cancel_before_the_deadline_replaces_a_timeout(factory, what, reason, pending).await?;
    }
    Ok(())
}

async fn a_cancel_after_the_deadline_keeps_deadline_exceeded<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, short(new_call(&create(), conformance_start()))).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let deadline = running.call.deadline;
    fixture.clock().set(deadline)?;
    backend.resolve(deadline_of(running.call_id())).await?;
    let stopped = record_of(backend, &running.call_id()).await?;
    let cancelled_at = fixture.clock().advance(Duration::from_secs(1))?;

    assert!(
        matches!(backend
            .cancel(by_id(running.call_id()), cancel_request(REASON))
            .await?, CancelResult::Stopping { call_id, .. } if call_id == running.call_id()),
        "a cancel after the deadline leaves the call stopping"
    );
    let deadline_exceeded = call_outcome(
        running.call_id(),
        OutcomeCode::DeadlineExceeded,
        Executed::Unknown,
        1,
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        CallRecord {
            cancel: Some(CancelMark {
                requested_at: cancelled_at,
                reason: REASON.to_owned(),
                by: "client-a".to_owned(),
            }),
            ..stopping_record(&stopped, &deadline_exceeded, REASON, deadline)
        },
        "the deadline's pending outcome stays; the cancel's reason reaches the stopping attempt"
    );
    await_event(
        &mut node_events,
        &Event::CancelAttempt {
            attempt: running.attempt(),
            reason: REASON.to_owned(),
        },
    )
    .await?;
    backend
        .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(deadline_exceeded),
        "deadline then cancel ends DEADLINE_EXCEEDED"
    );
    Ok(())
}

async fn the_deadline_after_a_cancel_keeps_cancelled<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, short(new_call(&create(), conformance_start()))).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let cancelled_at = fixture.clock().advance(Duration::from_secs(1))?;
    backend
        .cancel(by_id(running.call_id()), cancel_request(REASON))
        .await?;
    let cancelled_record = record_of(backend, &running.call_id()).await?;
    fixture.clock().set(running.call.deadline)?;

    assert!(
        matches!(
            backend.resolve(deadline_of(running.call_id())).await?,
            Transition::Applied(_)
        ),
        "the deadline of a cancelled call that is still stopping applies"
    );
    let pending = cancelled(running.call_id(), Executed::Unknown, 1);
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        stopping_record(&cancelled_record, &pending, "DEADLINE", cancelled_at),
        "the cancel's pending outcome stays; the deadline's reason reaches the stopping attempt"
    );
    await_event(
        &mut node_events,
        &Event::CancelAttempt {
            attempt: running.attempt(),
            reason: "DEADLINE".to_owned(),
        },
    )
    .await?;
    backend
        .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(pending),
        "cancel then deadline ends CANCELLED"
    );
    Ok(())
}

async fn a_cancel_before_the_deadline_replaces_a_timeout<F: BackendFactory>(
    factory: &F,
    what: &str,
    reason: ResolveReason,
    pending: Outcome,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_timers(backend, &create(), Some(5_000), Some(5_000)).await?;
    let running = run(&fixture, short(call)).await?;
    let timed_out_at = later(conformance_start(), Duration::from_secs(5));
    fixture.clock().set(timed_out_at)?;
    let next = Next::Stop {
        pending_outcome: pending.clone(),
    };
    backend
        .resolve(of_attempt(reason, &running.attempt(), next))
        .await?;
    let timeout_pending = with_detail_code(
        call_outcome(running.call_id(), pending.code(), Executed::Unknown, 1),
        &pending.detail_code,
    );
    let pending_outcomes = |record: &CallRecord| {
        record
            .branches
            .iter()
            .map(|branch| branch.pending_outcome.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        pending_outcomes(&record_of(backend, &running.call_id()).await?),
        vec![Some(timeout_pending)],
        "the pending outcome of {what} stands until a cancel or the deadline"
    );

    backend
        .cancel(by_id(running.call_id()), cancel_request(REASON))
        .await?;
    let stopped = record_of(backend, &running.call_id()).await?;
    assert_eq!(
        (
            pending_outcomes(&stopped),
            stopped
                .branches
                .iter()
                .flat_map(|branch| branch
                    .attempts
                    .iter()
                    .map(|attempt| attempt.stopping.clone()))
                .collect::<Vec<_>>()
        ),
        (
            vec![Some(cancelled(running.call_id(), Executed::Unknown, 1))],
            vec![Some(StoppingMark {
                reason: REASON.to_owned(),
                since: timed_out_at,
            })]
        ),
        "an explicit cancel replaces the pending outcome of {what}"
    );
    backend
        .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(cancelled(running.call_id(), Executed::Unknown, 1)),
        "the call ends CANCELLED after {what}"
    );
    Ok(())
}

/// The two timers whose pending outcome a cancel may replace, with the outcome each decides.
pub(super) fn timers() -> [(&'static str, ResolveReason, Outcome); 2] {
    [
        (
            "an attempt timeout",
            ResolveReason::AttemptTimedOut,
            decided(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
        ),
        (
            "a missed progress report",
            ResolveReason::ProgressMissed,
            decided(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
        ),
    ]
}

/// A running call whose timer has stopped its attempt with `pending`, with the clock at the timer's instant.
async fn timed_out<B: Backend>(
    fixture: &ConformanceFixture<B>,
    reason: ResolveReason,
    pending: &Outcome,
) -> Result<super::scenarios::Running, ConformanceError> {
    let backend = fixture.backend();
    let call = call_with_timers(backend, &create(), Some(5_000), Some(5_000)).await?;
    let running = run(fixture, short(call)).await?;
    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(5)))?;
    backend
        .resolve(of_attempt(
            reason,
            &running.attempt(),
            Next::Stop {
                pending_outcome: pending.clone(),
            },
        ))
        .await?;
    Ok(running)
}

async fn the_pending_outcomes<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: CallId,
) -> Result<Vec<Option<Outcome>>, ConformanceError> {
    Ok(record_of(backend, &call_id)
        .await?
        .branches
        .iter()
        .map(|branch| branch.pending_outcome.clone())
        .collect())
}

pub async fn f218_a_cancel_at_or_after_the_call_deadline_leaves_deadline_exceeded_where_a_timer_had_stopped_the_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (what, reason, pending) in timers() {
        for deadline_applied_first in [true, false] {
            let fixture = ConformanceFixture::new(factory).await?;
            let backend = fixture.backend();
            let running = timed_out(&fixture, reason.clone(), &pending).await?;
            let mut node_events = backend
                .subscribe(&[Channel::Node(running.responder.node_id)])
                .await?;
            fixture.clock().set(running.call.deadline)?;
            let deadline_exceeded = call_outcome(
                running.call_id(),
                OutcomeCode::DeadlineExceeded,
                Executed::Unknown,
                1,
            );
            let after = if deadline_applied_first {
                "after the deadline was applied"
            } else {
                "at the deadline instant, before it was applied"
            };
            if deadline_applied_first {
                backend.resolve(deadline_of(running.call_id())).await?;
                assert_eq!(
                    the_pending_outcomes(backend, running.call_id()).await?,
                    vec![Some(deadline_exceeded.clone())],
                    "the call deadline replaces the pending outcome of {what}, which no cancel has replaced"
                );
                fixture.clock().advance(Duration::from_secs(1))?;
            }

            assert!(
                matches!(backend
                    .cancel(by_id(running.call_id()), cancel_request(REASON))
                    .await?, CancelResult::Stopping { call_id, .. } if call_id == running.call_id()),
                "a cancel {after} on {what} leaves the call stopping"
            );

            assert_eq!(
                the_pending_outcomes(backend, running.call_id()).await?,
                vec![Some(deadline_exceeded.clone())],
                "a cancel {after} does not replace the pending outcome of {what}: the call deadline's stands"
            );
            assert!(
                record_of(backend, &running.call_id())
                    .await?
                    .cancel
                    .is_some(),
                "the cancel {after} is recorded"
            );
            await_event(
                &mut node_events,
                &Event::CancelAttempt {
                    attempt: running.attempt(),
                    reason: REASON.to_owned(),
                },
            )
            .await?;
            backend
                .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
                .await?;
            assert_eq!(
                record_of(backend, &running.call_id()).await?.outcome,
                Some(deadline_exceeded),
                "the call ends DEADLINE_EXCEEDED after {what} and a cancel {after}"
            );
        }
    }
    Ok(())
}

pub async fn f219_a_cancel_before_the_call_deadline_replaces_a_timers_pending_outcome_and_the_deadline_then_keeps_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (what, reason, pending) in timers() {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = timed_out(&fixture, reason, &pending).await?;
        fixture
            .clock()
            .set(earlier(running.call.deadline, ONE_MICROSECOND))?;
        let cancelled = cancelled(running.call_id(), Executed::Unknown, 1);

        backend
            .cancel(by_id(running.call_id()), cancel_request(REASON))
            .await?;
        assert_eq!(
            the_pending_outcomes(backend, running.call_id()).await?,
            vec![Some(cancelled.clone())],
            "a cancel one microsecond before the deadline replaces the pending outcome of {what}"
        );

        fixture.clock().set(running.call.deadline)?;
        backend.resolve(deadline_of(running.call_id())).await?;
        assert_eq!(
            the_pending_outcomes(backend, running.call_id()).await?,
            vec![Some(cancelled.clone())],
            "the deadline after that cancel keeps CANCELLED over {what}"
        );
        backend
            .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
            .await?;
        assert_eq!(
            record_of(backend, &running.call_id()).await?.outcome,
            Some(cancelled),
            "the call ends CANCELLED after {what}"
        );
    }
    Ok(())
}

/// How the attempt a timer stopped ends before any reaper applied the call deadline.
#[derive(Clone, Copy)]
enum EndOfAttempt {
    CancelAcknowledged,
    StopGraceExpired,
    LeaseLost,
}

impl EndOfAttempt {
    const ALL: [Self; 3] = [
        Self::CancelAcknowledged,
        Self::StopGraceExpired,
        Self::LeaseLost,
    ];

    fn what(self) -> &'static str {
        match self {
            Self::CancelAcknowledged => "a cancel the responder acknowledged",
            Self::StopGraceExpired => "the stop grace",
            Self::LeaseLost => "a lost lease",
        }
    }

    async fn ends<B: Backend>(
        self,
        backend: &FaultyBackend<B>,
        attempt: &AttemptRef,
    ) -> Result<(), ConformanceError> {
        match self {
            Self::CancelAcknowledged => {
                backend
                    .complete(attempt, AttemptResult::Cancelled, Next::Final)
                    .await?;
            }
            Self::StopGraceExpired => {
                backend
                    .resolve(of_attempt(
                        ResolveReason::StopGraceExpired,
                        attempt,
                        Next::Final,
                    ))
                    .await?;
            }
            Self::LeaseLost => {
                backend
                    .resolve(of_attempt(ResolveReason::AttemptLost, attempt, Next::Final))
                    .await?;
            }
        }
        Ok(())
    }
}

/// A running call whose timer stopped its attempt with `pending` at five seconds, whose deadline is the instant
/// the attempt's lease ends, and whose stop grace is over by then, with the clock at the timer's instant.
async fn timed_out_before_its_deadline<B: Backend>(
    fixture: &ConformanceFixture<B>,
    reason: ResolveReason,
    pending: &Outcome,
) -> Result<super::scenarios::Running, ConformanceError> {
    let backend = fixture.backend();
    let mut call = call_with_timers(backend, &create(), Some(5_000), Some(5_000)).await?;
    call.record.stop_grace_ms = u64::try_from(STOP_GRACE.as_millis()).unwrap_or(u64::MAX);
    call.deadline = later(conformance_start(), ATTEMPT_LEASE_TTL);
    let running = run(fixture, call).await?;
    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(5)))?;
    backend
        .resolve(of_attempt(
            reason,
            &running.attempt(),
            Next::Stop {
                pending_outcome: pending.clone(),
            },
        ))
        .await?;
    Ok(running)
}

/// [`timed_out_before_its_deadline`], with the clock moved to the deadline instant.
async fn timed_out_at_its_deadline<B: Backend>(
    fixture: &ConformanceFixture<B>,
    reason: ResolveReason,
    pending: &Outcome,
) -> Result<super::scenarios::Running, ConformanceError> {
    let running = timed_out_before_its_deadline(fixture, reason, pending).await?;
    fixture.clock().set(running.call.deadline)?;
    Ok(running)
}

pub async fn f225_the_end_of_an_attempt_a_timer_stopped_at_or_after_the_call_deadline_completes_the_call_deadline_exceeded_before_the_reaper_ran<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (timer, reason, pending) in timers() {
        for end in EndOfAttempt::ALL {
            for after_the_deadline in [false, true] {
                let fixture = ConformanceFixture::new(factory).await?;
                let backend = fixture.backend();
                let running = timed_out_at_its_deadline(&fixture, reason.clone(), &pending).await?;
                let when = if after_the_deadline {
                    fixture.clock().advance(Duration::from_secs(1))?;
                    "after the deadline"
                } else {
                    "at the deadline instant"
                };

                end.ends(backend, &running.attempt()).await?;

                assert_eq!(
                    record_of(backend, &running.call_id()).await?.outcome,
                    Some(call_outcome(
                        running.call_id(),
                        OutcomeCode::DeadlineExceeded,
                        Executed::Unknown,
                        1
                    )),
                    "{} ending the attempt {timer} stopped {when}, before the deadline was applied, completes the call DEADLINE_EXCEEDED",
                    end.what()
                );
            }
        }
    }
    Ok(())
}

pub async fn f226_the_end_of_an_attempt_a_timer_stopped_before_the_call_deadline_keeps_the_timers_outcome_and_a_winning_result_after_it_wins<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (timer, reason, pending) in timers() {
        for end in [
            EndOfAttempt::CancelAcknowledged,
            EndOfAttempt::StopGraceExpired,
        ] {
            let fixture = ConformanceFixture::new(factory).await?;
            let backend = fixture.backend();
            let running = timed_out_before_its_deadline(&fixture, reason.clone(), &pending).await?;
            let expected = with_detail_code(
                call_outcome(running.call_id(), pending.code(), Executed::Unknown, 1),
                &pending.detail_code,
            );
            fixture
                .clock()
                .set(earlier(running.call.deadline, ONE_MICROSECOND))?;

            end.ends(backend, &running.attempt()).await?;

            assert_eq!(
                record_of(backend, &running.call_id()).await?.outcome,
                Some(expected),
                "{} ending the attempt {timer} stopped one microsecond before the deadline completes the call with the timer's outcome",
                end.what()
            );
        }

        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = timed_out_at_its_deadline(&fixture, reason, &pending).await?;
        fixture.clock().advance(Duration::from_secs(1))?;
        backend
            .complete(&running.attempt(), ok_result("late"), Next::Final)
            .await?;
        let outcome = record_of(backend, &running.call_id()).await?.outcome;
        assert_eq!(
            outcome.map(|outcome| (outcome.code(), outcome.executed())),
            Some((OutcomeCode::Ok, Executed::Yes)),
            "a result that wins after the deadline replaced the outcome {timer} left completes the call OK"
        );
    }
    Ok(())
}

pub async fn f227_a_cancel_at_or_after_the_call_deadline_of_a_call_with_no_pending_outcome_ends_it_cancelled<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for after_the_deadline in [false, true] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let running = run(&fixture, short(new_call(&create(), conformance_start()))).await?;
        fixture.clock().set(running.call.deadline)?;
        if after_the_deadline {
            fixture.clock().advance(Duration::from_secs(1))?;
        }

        backend
            .cancel(by_id(running.call_id()), cancel_request(REASON))
            .await?;
        backend
            .complete(&running.attempt(), AttemptResult::Cancelled, Next::Final)
            .await?;

        assert_eq!(
            record_of(backend, &running.call_id()).await?.outcome,
            Some(cancelled(running.call_id(), Executed::Unknown, 1)),
            "a cancel {} on a call with no pending outcome ends it CANCELLED",
            if after_the_deadline {
                "after its deadline"
            } else {
                "at its deadline instant"
            }
        );
    }
    Ok(())
}

pub async fn f124_cancel_rejects_a_long_reason_and_keeps_the_first_cancel_of_a_running_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), conformance_start()),
    )
    .await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let unchanged = record_of(backend, &running.call_id()).await?;

    let too_long = "é".repeat(257);
    let rejected = backend
        .cancel(by_id(running.call_id()), cancel_request(&too_long))
        .await;
    assert!(
        matches!(rejected, Err(BackendError::Invalid { .. })),
        "a reason longer than 256 characters is invalid: {rejected:?}"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        unchanged,
        "the rejected cancel changed nothing"
    );

    let longest = "é".repeat(256);
    let cancelled_at = fixture.clock().advance(Duration::from_secs(1))?;
    assert!(
        matches!(backend
            .cancel(by_id(running.call_id()), cancel_request(&longest))
            .await?, CancelResult::Stopping { call_id, .. } if call_id == running.call_id()),
        "a reason of 256 characters is accepted"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: running.attempt(),
            reason: longest.clone(),
        }
    );
    let first_cancel = record_of(backend, &running.call_id()).await?;
    fixture.clock().advance(Duration::from_secs(1))?;
    assert!(
        matches!(backend
            .cancel(by_id(running.call_id()), cancel_request("again"))
            .await?, CancelResult::Stopping { call_id, .. } if call_id == running.call_id()),
        "cancelling again is idempotent"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        first_cancel,
        "the first cancel is kept"
    );
    assert_eq!(
        first_cancel.cancel.map(|mark| mark.requested_at),
        Some(cancelled_at)
    );
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            std::future::poll_fn(|cx| node_events.as_mut().poll_next(cx))
        )
        .await
        .is_err(),
        "the repeated cancel told the node nothing new"
    );
    Ok(())
}
