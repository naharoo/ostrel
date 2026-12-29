use std::collections::BTreeMap;

use bytes::Bytes;
use ostrel_backend::types::{
    AttemptMove, AttemptPhase, CallMove, CallSummary, CancelResult, ForwardedToken, LedTo, Made,
    Moved, QueueGroup, StoppingMark, StoredResult,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Progress};

use super::*;
use crate::state::call_effects::{CallEffects, CancelNotice, Enqueue, StoppedAttempt};
use crate::state::queues::QueuedInvocation;
use crate::state::test_support::{
    QUEUE_EXPIRES_AT, RESULT_RETENTION_MS, app_error_result, attempt, create, deadline_after,
    declared_error, group, new_call, reported, session, ts,
};

const REASON: &str = "caller gave up";

fn admitted(change: impl FnOnce(&mut NewCall)) -> StoredCall {
    let mut call = new_call(&create(), ts(10_000));
    change(&mut call);
    let snapshot = CallSnapshot::parse(&call).unwrap();
    StoredCall::new(call.clone(), snapshot, deadline_after(&call, ts(0)), ts(0))
}

fn queued() -> StoredCall {
    let mut stored = admitted(|_| {});
    stored.queue(
        AttemptNumber::FIRST,
        QueueGroup::Group(group("default")),
        ts(QUEUE_EXPIRES_AT),
        crate::state::test_support::span(),
        ts(0),
    );
    stored
}

/// A call whose first attempt was claimed at 100 on `node_id`, leased until 200.
fn claimed(node_id: NodeId) -> AttemptRecord {
    AttemptRecord {
        redelivered: false,
        client_id: "client-a".to_owned(),
        attempt: AttemptNumber::FIRST,
        group: group("default"),
        reg_id: RegId::generate(),
        session_id: session("s1"),
        node_id,
        labels: BTreeMap::new(),
        claimed_at: ts(100),
        lease_expires_at: ts(200),
        stopping: None,
        outcome: None,
        ended_at: None,
        span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
    }
}

fn running_with(change: impl FnOnce(&mut NewCall)) -> (StoredCall, NodeId) {
    let mut stored = admitted(change);
    stored.queue(
        AttemptNumber::FIRST,
        QueueGroup::Group(group("default")),
        ts(QUEUE_EXPIRES_AT),
        crate::state::test_support::span(),
        ts(0),
    );
    let node_id = NodeId::generate();
    stored.start(claimed(node_id));
    (stored, node_id)
}

fn running() -> (StoredCall, NodeId) {
    running_with(|_| {})
}

/// Attempt timers and stop grace in milliseconds, each a thousand microseconds of test time.
fn timers(
    attempt_timeout_ms: Option<u64>,
    progress_interval_ms: Option<u64>,
    stop_grace_ms: u64,
) -> impl FnOnce(&mut NewCall) {
    move |call| {
        let policy = call.record.policy.as_mut().unwrap();
        policy.attempt_timeout_ms = attempt_timeout_ms;
        policy.progress_interval_ms = progress_interval_ms;
        call.record.stop_grace_ms = stop_grace_ms;
    }
}

fn first(stored: &StoredCall) -> AttemptRef {
    attempt(stored.admitted().call_id, 1)
}

fn call_id(stored: &StoredCall) -> CallId {
    stored.admitted().call_id
}

fn of(code: OutcomeCode, executed: Executed) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        ..Outcome::default()
    }
}

fn call_level(
    stored: &StoredCall,
    code: OutcomeCode,
    executed: Executed,
    attempts: u32,
) -> Outcome {
    Outcome {
        attempts,
        call_id: call_id(stored).to_string(),
        ..of(code, executed)
    }
}

fn with_detail_code(outcome: Outcome, detail_code: &str) -> Outcome {
    Outcome {
        detail_code: detail_code.to_owned(),
        ..outcome
    }
}

fn ok() -> AttemptResult {
    AttemptResult::Ok {
        result: Bytes::from_static(b"done"),
    }
}

fn mark(at: i64) -> CancelMark {
    CancelMark {
        requested_at: ts(at),
        reason: REASON.to_owned(),
        by: "client-a".to_owned(),
    }
}

fn decided(code: OutcomeCode, detail_code: &str) -> Outcome {
    with_detail_code(
        Outcome {
            code: code.into(),
            ..Outcome::default()
        },
        detail_code,
    )
}

fn branch(stored: &StoredCall) -> BranchRecord {
    stored.record().branches.into_iter().next().unwrap()
}

fn only_attempt(stored: &StoredCall) -> AttemptRecord {
    branch(stored).attempts.into_iter().next().unwrap()
}

fn completed(changed_attempt: &AttemptRef) -> CallEffects {
    CallEffects {
        ended: vec![changed_attempt.clone()],
        changed: Some(CallState::Completed),
        ..CallEffects::default()
    }
}

fn stopping(
    attempt_ref: &AttemptRef,
    node_id: NodeId,
    reason: &str,
    grace: Option<Ts>,
) -> CallEffects {
    CallEffects {
        stopped: vec![StoppedAttempt {
            attempt_ref: attempt_ref.clone(),
            stop_grace_due: grace,
        }],
        cancels: vec![CancelNotice {
            attempt_ref: attempt_ref.clone(),
            node_id,
            reason: reason.to_owned(),
        }],
        changed: Some(CallState::Running),
        ..CallEffects::default()
    }
}

fn forwarded(attempt_ref: &AttemptRef, node_id: NodeId, reason: &str) -> CallEffects {
    CallEffects {
        cancels: vec![CancelNotice {
            attempt_ref: attempt_ref.clone(),
            node_id,
            reason: reason.to_owned(),
        }],
        changed: Some(CallState::Running),
        ..CallEffects::default()
    }
}

fn the_user_token() -> ForwardedToken {
    ForwardedToken::new(Bytes::from_static(b"the user token"))
}

#[test]
fn a_stored_call_keeps_its_forwarded_token_in_its_record_alone_and_deletes_it_when_it_completes() {
    let (mut stored, _node) = running_with(|call| call.forwarded_token = Some(the_user_token()));
    let attempt_ref = first(&stored);

    assert_eq!(stored.forwarded_token(), Some(&the_user_token()));
    assert_eq!(
        stored.admitted().forwarded_token,
        None,
        "the admitted call holds no second copy"
    );

    stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));

    assert_eq!(stored.forwarded_token(), None);
    assert_eq!(stored.record().forwarded_token, None);
    assert_eq!(stored.admitted().forwarded_token, None);
}

#[test]
fn an_ok_completes_the_call_and_ends_its_attempt() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    let claimed_attempt = only_attempt(&stored);

    let (completion, effects) =
        stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(effects, completed(&attempt_ref));
    let record = stored.record();
    let outcome = call_level(&stored, OutcomeCode::Ok, Executed::Yes, 1);
    assert_eq!(
        (record.state, record.outcome),
        (CallState::Completed, Some(outcome.clone()))
    );
    let branch = branch(&stored);
    assert_eq!(
        (branch.state, branch.pending_outcome, branch.outcome),
        (CallState::Completed, None, Some(outcome))
    );
    assert_eq!(
        only_attempt(&stored),
        AttemptRecord {
            redelivered: false,
            client_id: "client-a".to_owned(),
            outcome: Some(of(OutcomeCode::Ok, Executed::Yes)),
            ended_at: Some(ts(150)),
            ..claimed_attempt
        }
    );
}

#[test]
fn a_winning_result_of_a_stopping_attempt_replaces_its_pending_outcome() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    stored.cancel(mark(120), ts(120));

    let (completion, _effects) =
        stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(
        stored.record().outcome,
        Some(call_level(&stored, OutcomeCode::Ok, Executed::Yes, 1))
    );
    assert_eq!(branch(&stored).pending_outcome, None);
}

#[test]
fn a_retryable_declared_error_completes_the_call_with_it_executed_no() {
    let (mut stored, _node) = running();
    let retryable = app_error_result(true);

    stored.complete_result(&first(&stored), reported(retryable), &Next::Final, ts(150));

    assert_eq!(
        stored.record().outcome,
        Some(Outcome {
            app_error: Some(declared_error(true)),
            ..call_level(&stored, OutcomeCode::AppError, Executed::No, 1)
        })
    );
    assert_eq!(
        only_attempt(&stored).outcome,
        Some(Outcome {
            app_error: Some(declared_error(true)),
            ..of(OutcomeCode::AppError, Executed::No)
        })
    );
}

#[test]
fn a_failure_completes_the_call_responder_failed_with_its_detail() {
    let (mut stored, _node) = running();
    let failed = AttemptResult::Failed {
        detail: "handler crashed".to_owned(),
        detail_code: "PANIC".to_owned(),
    };

    stored.complete_result(&first(&stored), reported(failed), &Next::Final, ts(150));

    assert_eq!(
        stored.record().outcome,
        Some(Outcome {
            detail: "handler crashed".to_owned(),
            ..with_detail_code(
                call_level(&stored, OutcomeCode::ResponderFailed, Executed::Unknown, 1),
                "PANIC"
            )
        })
    );
}

#[test]
fn an_acknowledged_cancel_makes_the_pending_outcome_final() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    stored.cancel(mark(120), ts(120));

    let (completion, effects) = stored.complete_result(
        &attempt_ref,
        reported(AttemptResult::Cancelled),
        &Next::Final,
        ts(150),
    );

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(effects, completed(&attempt_ref));
    assert_eq!(
        stored.record().outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(
        only_attempt(&stored).outcome,
        Some(of(OutcomeCode::Cancelled, Executed::Unknown))
    );
}

#[test]
fn a_failure_of_a_stopping_attempt_makes_the_pending_outcome_final() {
    let (mut stored, _node) = running();
    stored.cancel(mark(120), ts(120));
    let failed = AttemptResult::Failed {
        detail: String::new(),
        detail_code: String::new(),
    };

    stored.complete_result(&first(&stored), reported(failed), &Next::Final, ts(150));

    assert_eq!(
        stored.record().outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(
        only_attempt(&stored).outcome,
        Some(of(OutcomeCode::ResponderFailed, Executed::Unknown))
    );
}

#[test]
fn an_exact_replay_returns_the_original_completion_and_changes_nothing() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));
    let completed_record = stored.record();

    let replayed = stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(160));

    assert_eq!(
        replayed,
        (
            Completion::Accepted {
                is_final: true,
                moved: Moved {
                    made: Made::Replay,
                    call: CallMove {
                        sampled: false,
                        trace_id: None,
                        led_to: LedTo::Nothing,
                        op: create(),
                        exchange_pattern: ExchangePattern::RequestResponse,
                        admitted_at: ts(0),
                        left: CallState::Completed,
                        entered: CallState::Completed,
                        outcome: Some(call_level(&stored, OutcomeCode::Ok, Executed::Yes, 1)),
                    },
                    attempts: vec![AttemptMove {
                        op: create(),
                        group: group("default"),
                        attempt: attempt_ref.clone(),
                        left: AttemptPhase::Ended,
                        entered: AttemptPhase::Ended,
                        outcome: Some(of(OutcomeCode::Ok, Executed::Yes)),
                    }],
                },
            },
            CallEffects::default()
        )
    );
    assert_eq!(stored.record(), completed_record);
}

#[test]
fn another_result_after_the_final_one_is_already_completed() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));
    let completed_record = stored.record();

    let late = stored.complete_result(
        &attempt_ref,
        reported(AttemptResult::Cancelled),
        &Next::Final,
        ts(160),
    );

    assert_eq!(late, (Completion::AlreadyCompleted, CallEffects::default()));
    assert_eq!(stored.record(), completed_record);
}

#[test]
fn a_result_for_an_attempt_never_claimed_is_gone() {
    let (mut stored, _node) = running();
    let others = [
        attempt(call_id(&stored), 2),
        AttemptRef {
            branch: Branch::Group(group("default")),
            ..first(&stored)
        },
    ];

    for other in others {
        assert_eq!(
            stored.complete_result(&other, reported(ok()), &Next::Final, ts(150)),
            (Completion::Gone, CallEffects::default())
        );
    }
    assert_eq!(stored.state(), CallState::Running);
}

#[test]
fn a_result_for_an_ended_attempt_of_a_call_not_final_is_gone() {
    let (mut stored, _node) = running();
    stored.attempts[0].record.ended_at = Some(ts(140));

    assert_eq!(
        stored.complete_result(&first(&stored), reported(ok()), &Next::Final, ts(150)),
        (Completion::Gone, CallEffects::default())
    );
}

#[test]
fn a_lost_lease_ends_the_attempt_responder_lost_once_the_lease_has_ended() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);

    assert_eq!(
        stored.end_attempt(&attempt_ref, &AttemptEnd::Lost, &Next::Final, ts(199)),
        None
    );
    let effects = stored.end_attempt(&attempt_ref, &AttemptEnd::Lost, &Next::Final, ts(200));

    assert_eq!(effects, Some(completed(&attempt_ref)));
    assert_eq!(
        stored.record().outcome,
        Some(call_level(
            &stored,
            OutcomeCode::ResponderLost,
            Executed::Unknown,
            1
        ))
    );
    let ended = only_attempt(&stored);
    assert_eq!(
        (ended.outcome, ended.ended_at),
        (
            Some(of(OutcomeCode::ResponderLost, Executed::Unknown)),
            Some(ts(200))
        )
    );
}

#[test]
fn a_lost_lease_of_a_stopping_attempt_makes_the_pending_outcome_final() {
    let (mut stored, _node) = running();
    stored.cancel(mark(120), ts(120));

    stored.end_attempt(&first(&stored), &AttemptEnd::Lost, &Next::Final, ts(200));

    assert_eq!(
        stored.record().outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
}

#[test]
fn the_stop_grace_ends_a_stopping_attempt_with_the_pending_outcome() {
    let (mut stored, _node) = running_with(timers(None, None, 1));
    let attempt_ref = first(&stored);
    assert_eq!(
        stored.end_attempt(
            &attempt_ref,
            &AttemptEnd::StopGraceEnded,
            &Next::Final,
            ts(5_000)
        ),
        None,
        "an attempt that is not stopping has no stop grace to end"
    );
    stored.cancel(mark(150), ts(150));

    assert_eq!(
        stored.end_attempt(
            &attempt_ref,
            &AttemptEnd::StopGraceEnded,
            &Next::Final,
            ts(1_149)
        ),
        None
    );
    let effects = stored.end_attempt(
        &attempt_ref,
        &AttemptEnd::StopGraceEnded,
        &Next::Final,
        ts(1_150),
    );

    assert_eq!(effects, Some(completed(&attempt_ref)));
    assert_eq!(
        stored.record().outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(
        only_attempt(&stored).outcome,
        Some(of(OutcomeCode::Cancelled, Executed::Unknown))
    );
}

#[test]
fn without_a_stop_grace_a_stopping_attempt_never_ends_by_it() {
    let (mut stored, _node) = running();
    stored.cancel(mark(150), ts(150));

    assert_eq!(
        stored.end_attempt(
            &first(&stored),
            &AttemptEnd::StopGraceEnded,
            &Next::Final,
            ts(i64::MAX)
        ),
        None
    );
    assert_eq!(stored.state(), CallState::Running);
}

#[test]
fn a_failure_ends_the_attempt_and_the_call_with_the_decided_outcome() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    let drained = AttemptEnd::Failed(decided(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT"));

    let effects = stored.end_attempt(&attempt_ref, &drained, &Next::Final, ts(150));

    assert_eq!(effects, Some(completed(&attempt_ref)));
    assert_eq!(
        stored.record().outcome,
        Some(with_detail_code(
            call_level(&stored, OutcomeCode::ResponderFailed, Executed::Unknown, 1),
            "DRAIN_TIMEOUT"
        ))
    );
    assert_eq!(
        only_attempt(&stored).outcome,
        Some(with_detail_code(
            of(OutcomeCode::ResponderFailed, Executed::Unknown),
            "DRAIN_TIMEOUT"
        ))
    );
}

#[test]
fn an_attempt_never_claimed_or_already_ended_does_not_end() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);

    assert_eq!(
        stored.end_attempt(
            &attempt(call_id(&stored), 2),
            &AttemptEnd::Lost,
            &Next::Final,
            ts(500)
        ),
        None
    );
    stored.end_attempt(&attempt_ref, &AttemptEnd::Lost, &Next::Final, ts(500));
    let ended = stored.record();
    assert_eq!(
        stored.end_attempt(&attempt_ref, &AttemptEnd::Lost, &Next::Final, ts(600)),
        None
    );
    assert_eq!(stored.record(), ended);
}

#[test]
fn an_attempt_timeout_stops_the_attempt_with_its_pending_outcome_once_due() {
    let (mut stored, node_id) = running_with(timers(Some(1), None, 1));
    let attempt_ref = first(&stored);
    let timed_out = AttemptStop::TimedOut(Followed::Pending(decided(
        OutcomeCode::DeadlineExceeded,
        "ATTEMPT_TIMEOUT",
    )));

    assert_eq!(
        stored.stop_attempt(&attempt_ref, &timed_out, ts(1_099)),
        None
    );
    let effects = stored.stop_attempt(&attempt_ref, &timed_out, ts(1_100));

    assert_eq!(
        effects,
        Some(stopping(
            &attempt_ref,
            node_id,
            "ATTEMPT_TIMEOUT",
            Some(ts(2_100))
        ))
    );
    let record = stored.record();
    assert_eq!((record.state, record.outcome), (CallState::Running, None));
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(with_detail_code(
            call_level(&stored, OutcomeCode::DeadlineExceeded, Executed::Unknown, 1),
            "ATTEMPT_TIMEOUT"
        ))
    );
    assert_eq!(
        only_attempt(&stored).stopping,
        Some(StoppingMark {
            reason: "ATTEMPT_TIMEOUT".to_owned(),
            since: ts(1_100),
        })
    );
}

#[test]
fn missed_progress_is_due_a_progress_interval_after_the_latest_report() {
    let (mut stored, node_id) = running_with(timers(None, Some(1), 0));
    let attempt_ref = first(&stored);
    let missed = AttemptStop::ProgressMissed(Followed::Pending(decided(
        OutcomeCode::ResponderFailed,
        "PROGRESS_TIMEOUT",
    )));
    stored.renew(
        &attempt_ref,
        &renewal(node_id, 600, Some(report())),
        &|_| true,
        ts(150),
    );

    assert_eq!(stored.stop_attempt(&attempt_ref, &missed, ts(1_149)), None);
    assert_eq!(
        stored.stop_attempt(&attempt_ref, &missed, ts(1_150)),
        Some(stopping(&attempt_ref, node_id, "PROGRESS_TIMEOUT", None))
    );
}

#[test]
fn an_attempt_without_the_timer_never_stops_by_it() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);

    for stop in [
        AttemptStop::TimedOut(Followed::Pending(decided(
            OutcomeCode::DeadlineExceeded,
            "ATTEMPT_TIMEOUT",
        ))),
        AttemptStop::ProgressMissed(Followed::Pending(decided(
            OutcomeCode::ResponderFailed,
            "PROGRESS_TIMEOUT",
        ))),
    ] {
        assert_eq!(stored.stop_attempt(&attempt_ref, &stop, ts(i64::MAX)), None);
    }
}

#[test]
fn a_stopping_ended_or_unknown_attempt_does_not_stop_again() {
    let (mut stored, _node) = running_with(timers(Some(1), Some(1), 0));
    let attempt_ref = first(&stored);
    let timed_out = AttemptStop::TimedOut(Followed::Pending(decided(
        OutcomeCode::DeadlineExceeded,
        "ATTEMPT_TIMEOUT",
    )));
    stored.cancel(mark(150), ts(150));

    assert_eq!(
        stored.stop_attempt(&attempt_ref, &timed_out, ts(5_000)),
        None
    );
    assert_eq!(
        stored.stop_attempt(&attempt(call_id(&stored), 2), &timed_out, ts(5_000)),
        None
    );
    stored.complete_result(
        &attempt_ref,
        reported(AttemptResult::Cancelled),
        &Next::Final,
        ts(5_000),
    );
    assert_eq!(
        stored.stop_attempt(&attempt_ref, &timed_out, ts(5_000)),
        None
    );
}

#[test]
fn the_deadline_stops_a_running_call_once() {
    let (mut stored, node_id) = running();
    let attempt_ref = first(&stored);

    let effects = stored.stop_at_deadline(ts(10_000));

    assert_eq!(
        effects,
        Some(CallEffects {
            deadline_handled: true,
            ..stopping(&attempt_ref, node_id, "DEADLINE", None)
        })
    );
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(stored.stop_at_deadline(ts(10_001)), None);
}

#[test]
fn the_deadline_after_a_cancel_keeps_cancelled_and_forwards_its_reason() {
    let (mut stored, node_id) = running();
    let attempt_ref = first(&stored);
    stored.cancel(mark(150), ts(150));

    let effects = stored.stop_at_deadline(ts(10_000));

    assert_eq!(
        effects,
        Some(CallEffects {
            deadline_handled: true,
            ..forwarded(&attempt_ref, node_id, "DEADLINE")
        })
    );
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(
        only_attempt(&stored).stopping,
        Some(StoppingMark {
            reason: "DEADLINE".to_owned(),
            since: ts(150),
        })
    );
}

#[test]
fn a_failure_completes_an_admitted_call_without_attempts() {
    let mut stored = admitted(|_| {});

    let effects = stored.fail(
        &decided(OutcomeCode::NoResponders, ""),
        &Next::Final,
        ts(50),
    );

    assert_eq!(
        effects,
        Some(CallEffects {
            changed: Some(CallState::Completed),
            ..CallEffects::default()
        })
    );
    assert_eq!(
        stored.record().outcome,
        Some(call_level(
            &stored,
            OutcomeCode::NoResponders,
            Executed::No,
            0
        ))
    );
}

#[test]
fn a_failure_completes_a_queued_call_and_hands_back_its_invocation() {
    let mut stored = queued();

    let effects = stored.fail(&decided(OutcomeCode::Overloaded, ""), &Next::Final, ts(50));

    assert_eq!(
        effects,
        Some(CallEffects {
            dequeued: Some(QueuedInvocation {
                op: create(),
                group: QueueGroup::Group(group("default")),
                attempt_ref: first(&stored),
            }),
            changed: Some(CallState::Completed),
            ..CallEffects::default()
        })
    );
    assert_eq!(
        stored.record().outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Overloaded,
            Executed::No,
            1
        ))
    );
}

#[test]
fn a_failure_of_a_running_call_stops_it_with_the_failure_pending() {
    let (mut stored, node_id) = running();
    let attempt_ref = first(&stored);

    let effects = stored.fail(
        &decided(OutcomeCode::Internal, "KEY_UNAVAILABLE"),
        &Next::Final,
        ts(150),
    );

    assert_eq!(
        effects,
        Some(stopping(&attempt_ref, node_id, "INTERNAL", None))
    );
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(with_detail_code(
            call_level(&stored, OutcomeCode::Internal, Executed::Unknown, 1),
            "KEY_UNAVAILABLE"
        ))
    );
}

#[test]
fn a_completed_call_does_not_fail() {
    let (mut stored, _node) = running();
    stored.complete_result(&first(&stored), reported(ok()), &Next::Final, ts(150));
    let completed_record = stored.record();

    assert_eq!(
        stored.fail(&decided(OutcomeCode::Internal, ""), &Next::Final, ts(160)),
        None
    );
    assert_eq!(stored.record(), completed_record);
}

#[test]
fn cancelling_an_admitted_call_completes_it_cancelled_without_attempts() {
    let mut stored = admitted(|_| {});

    let (result, effects) = stored.cancel(mark(50), ts(50));

    let outcome = call_level(&stored, OutcomeCode::Cancelled, Executed::No, 0);
    assert!(
        matches!(result, CancelResult::Finished { call_id: b_call_id, outcome: b_outcome, .. } if b_call_id == call_id(&stored) && b_outcome == outcome)
    );
    assert_eq!(
        effects,
        CallEffects {
            changed: Some(CallState::Completed),
            ..CallEffects::default()
        }
    );
    let record = stored.record();
    assert_eq!(
        (record.state, record.outcome, record.cancel),
        (CallState::Completed, Some(outcome), Some(mark(50)))
    );
}

#[test]
fn cancelling_a_queued_call_hands_back_its_invocation() {
    let mut stored = queued();

    let (result, effects) = stored.cancel(mark(50), ts(50));

    assert!(
        matches!(result, CancelResult::Finished { call_id: b_call_id, outcome: b_outcome, .. } if b_call_id == call_id(&stored) && b_outcome == call_level(&stored, OutcomeCode::Cancelled, Executed::No, 1))
    );
    assert_eq!(
        effects.dequeued,
        Some(QueuedInvocation {
            op: create(),
            group: QueueGroup::Group(group("default")),
            attempt_ref: first(&stored),
        })
    );
}

#[test]
fn cancelling_a_running_call_stops_its_attempt_with_cancelled_pending() {
    let (mut stored, node_id) = running_with(timers(None, None, 1));
    let attempt_ref = first(&stored);

    let (result, effects) = stored.cancel(mark(150), ts(150));

    assert!(
        matches!(result, CancelResult::Stopping { call_id: b_call_id, .. } if b_call_id == call_id(&stored))
    );
    assert_eq!(
        effects,
        stopping(&attempt_ref, node_id, REASON, Some(ts(1_150)))
    );
    let record = stored.record();
    assert_eq!(
        (record.state, record.cancel),
        (CallState::Running, Some(mark(150)))
    );
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(
        only_attempt(&stored).stopping,
        Some(StoppingMark {
            reason: REASON.to_owned(),
            since: ts(150),
        })
    );
}

#[test]
fn cancelling_a_running_call_again_keeps_the_first_cancel() {
    let (mut stored, _node) = running();
    stored.cancel(mark(150), ts(150));
    let first_cancel = stored.record();

    let again = stored.cancel(
        CancelMark {
            reason: "again".to_owned(),
            ..mark(160)
        },
        ts(160),
    );

    let (result, effects) = again;
    assert!(
        matches!(result, CancelResult::Stopping { call_id: stopping, moved: Moved { made: Made::Replay, .. } } if stopping == call_id(&stored))
    );
    assert_eq!(effects, CallEffects::default());
    assert_eq!(stored.record(), first_cancel);
}

#[test]
fn a_cancel_replaces_a_pending_timeout_outcome_and_forwards_its_reason() {
    let (mut stored, node_id) = running_with(timers(Some(1), None, 0));
    let attempt_ref = first(&stored);
    stored.stop_attempt(
        &attempt_ref,
        &AttemptStop::TimedOut(Followed::Pending(decided(
            OutcomeCode::DeadlineExceeded,
            "ATTEMPT_TIMEOUT",
        ))),
        ts(1_100),
    );

    let (_result, effects) = stored.cancel(mark(1_200), ts(1_200));

    assert_eq!(effects, forwarded(&attempt_ref, node_id, REASON));
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(
        only_attempt(&stored).stopping,
        Some(StoppingMark {
            reason: REASON.to_owned(),
            since: ts(1_100),
        })
    );
}

fn stopped_by_a_timer(
    timers: impl FnOnce(&mut NewCall),
    stop: fn(Followed) -> AttemptStop,
) -> (StoredCall, NodeId) {
    let (mut stored, node_id) = running_with(timers);
    let attempt_ref = first(&stored);
    stored.stop_attempt(
        &attempt_ref,
        &stop(Followed::Pending(decided(
            OutcomeCode::ResponderFailed,
            "PROGRESS_TIMEOUT",
        ))),
        ts(1_100),
    );
    (stored, node_id)
}

#[test]
fn the_deadline_replaces_a_pending_timeout_outcome_with_its_own() {
    let (mut stored, _node) =
        stopped_by_a_timer(timers(None, Some(1), 0), AttemptStop::ProgressMissed);

    stored.stop_at_deadline(ts(10_000));

    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            1
        ))
    );
}

#[test]
fn a_cancel_at_the_deadline_instant_leaves_deadline_exceeded_where_a_timer_stopped_the_attempt() {
    let (mut stored, node_id) =
        stopped_by_a_timer(timers(None, Some(1), 0), AttemptStop::ProgressMissed);
    let attempt_ref = first(&stored);

    let (_result, effects) = stored.cancel(mark(10_000), ts(10_000));

    assert_eq!(effects, forwarded(&attempt_ref, node_id, REASON));
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(stored.record().cancel, Some(mark(10_000)));
}

#[test]
fn a_cancel_one_microsecond_before_the_deadline_replaces_the_pending_outcome_of_a_timer() {
    let (mut stored, _node) =
        stopped_by_a_timer(timers(None, Some(1), 0), AttemptStop::ProgressMissed);

    stored.cancel(mark(9_999), ts(9_999));
    stored.stop_at_deadline(ts(10_000));

    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
}

#[test]
fn a_cancel_at_the_deadline_instant_of_a_call_with_no_pending_outcome_decides_cancelled() {
    let (mut stored, _node) = running();

    stored.cancel(mark(10_000), ts(10_000));

    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::Cancelled,
            Executed::Unknown,
            1
        ))
    );
}

#[test]
fn a_cancel_after_the_deadline_keeps_the_deadline_outcome_and_forwards_its_reason() {
    let (mut stored, node_id) = running();
    let attempt_ref = first(&stored);
    stored.stop_at_deadline(ts(10_000));

    let (result, effects) = stored.cancel(mark(10_100), ts(10_100));

    assert!(
        matches!(result, CancelResult::Stopping { call_id: b_call_id, .. } if b_call_id == call_id(&stored))
    );
    assert_eq!(effects, forwarded(&attempt_ref, node_id, REASON));
    assert_eq!(
        branch(&stored).pending_outcome,
        Some(call_level(
            &stored,
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(stored.record().cancel, Some(mark(10_100)));
}

#[test]
fn cancelling_a_completed_call_returns_its_outcome_and_changes_nothing() {
    let (mut stored, _node) = running();
    stored.complete_result(&first(&stored), reported(ok()), &Next::Final, ts(150));
    let completed_record = stored.record();

    let (result, effects) = stored.cancel(mark(160), ts(160));

    assert!(
        matches!(result, CancelResult::Finished { call_id: b_call_id, outcome: b_outcome, .. } if b_call_id == call_id(&stored) && b_outcome == call_level(&stored, OutcomeCode::Ok, Executed::Yes, 1))
    );
    assert_eq!(effects, CallEffects::default());
    assert_eq!(stored.record(), completed_record);
}

fn renewal(node_id: NodeId, lease_expires_at: i64, report: Option<Progress>) -> Renewal {
    Renewal {
        session_id: session("s9"),
        node_id,
        lease_expires_at: ts(lease_expires_at),
        report: report.map(|progress| ReportedProgress {
            id: ReportId::from_nonzero(std::num::NonZeroU64::MIN),
            progress,
        }),
    }
}

fn report() -> Progress {
    Progress {
        percent: Some(40),
        message: "40% done".to_owned(),
        at: None,
    }
}

#[test]
fn renewing_a_live_attempt_moves_its_lease_session_and_node() {
    let (mut stored, _node) = running();
    let claimed_attempt = only_attempt(&stored);
    let resumed_on = NodeId::generate();

    let renewed = stored.renew(
        &first(&stored),
        &renewal(resumed_on, 400, None),
        &|_| true,
        ts(150),
    );

    assert_eq!(
        renewed,
        Renewed::Live {
            state: AttemptState::Running,
            progress_due: None,
            reported: false,
        }
    );
    assert_eq!(
        only_attempt(&stored),
        AttemptRecord {
            redelivered: false,
            client_id: "client-a".to_owned(),
            session_id: session("s9"),
            node_id: resumed_on,
            lease_expires_at: ts(400),
            ..claimed_attempt
        }
    );
    assert_eq!(stored.record().progress, None);
}

#[test]
fn a_progress_report_is_recorded_and_rearms_the_progress_interval() {
    let (mut stored, node_id) = running_with(timers(None, Some(1), 0));

    let renewed = stored.renew(
        &first(&stored),
        &renewal(node_id, 400, Some(report())),
        &|_| true,
        ts(150),
    );

    assert_eq!(
        renewed,
        Renewed::Live {
            state: AttemptState::Running,
            progress_due: Some(ts(1_150)),
            reported: true,
        }
    );
    assert_eq!(
        stored.record().progress,
        Some(Progress {
            at: Some(ts(150).into()),
            ..report()
        })
    );
}

#[test]
fn a_heartbeat_does_not_rearm_the_progress_interval() {
    let (mut stored, node_id) = running_with(timers(None, Some(1), 0));

    let renewed = stored.renew(
        &first(&stored),
        &renewal(node_id, 400, None),
        &|_| true,
        ts(150),
    );

    assert_eq!(
        renewed,
        Renewed::Live {
            state: AttemptState::Running,
            progress_due: None,
            reported: false,
        }
    );
}

#[test]
fn a_report_of_a_call_without_a_progress_interval_rearms_nothing() {
    let (mut stored, node_id) = running();

    let renewed = stored.renew(
        &first(&stored),
        &renewal(node_id, 400, Some(report())),
        &|_| true,
        ts(150),
    );

    assert_eq!(
        renewed,
        Renewed::Live {
            state: AttemptState::Running,
            progress_due: None,
            reported: true,
        }
    );
}

#[test]
fn a_stopping_attempt_is_asked_to_cancel_and_its_progress_is_not_rearmed() {
    let (mut stored, node_id) = running_with(timers(None, Some(1), 0));
    stored.cancel(mark(120), ts(120));

    let renewed = stored.renew(
        &first(&stored),
        &renewal(node_id, 400, Some(report())),
        &|_| true,
        ts(150),
    );

    assert_eq!(
        renewed,
        Renewed::Live {
            state: AttemptState::CancelRequested {
                reason: REASON.to_owned(),
            },
            progress_due: None,
            reported: true,
        }
    );
}

#[test]
fn an_attempt_whose_lease_ended_is_gone_and_not_renewed() {
    let (mut stored, node_id) = running();
    let before = stored.record();

    let renewed = stored.renew(
        &first(&stored),
        &renewal(node_id, 400, None),
        &|_| true,
        ts(200),
    );

    assert_eq!(renewed, Renewed::Gone);
    assert_eq!(stored.record(), before);
}

#[test]
fn an_ended_or_unknown_attempt_is_gone() {
    let (mut stored, node_id) = running();
    let attempt_ref = first(&stored);

    assert_eq!(
        stored.renew(
            &attempt(call_id(&stored), 2),
            &renewal(node_id, 400, None),
            &|_| true,
            ts(150)
        ),
        Renewed::Gone
    );
    stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));
    assert_eq!(
        stored.renew(
            &attempt_ref,
            &renewal(node_id, 400, None),
            &|_| true,
            ts(160)
        ),
        Renewed::Gone
    );
}

#[test]
fn a_winning_declared_error_completes_the_call_carrying_it() {
    let (mut stored, _node) = running();

    let (completion, _effects) = stored.complete_result(
        &first(&stored),
        reported(app_error_result(false)),
        &Next::Final,
        ts(150),
    );

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(
        stored.record().outcome,
        Some(Outcome {
            app_error: Some(declared_error(false)),
            ..call_level(&stored, OutcomeCode::AppError, Executed::Yes, 1)
        })
    );
}

/// When a call completed at `completed_at` expires: [`RESULT_RETENTION_MS`] later.
fn expires_after(completed_at: i64) -> Ts {
    let retention_micros = i64::try_from(RESULT_RETENTION_MS).unwrap() * 1_000;
    ts(completed_at + retention_micros)
}

fn retaining(retention_ms: u64) -> impl FnOnce(&mut NewCall) {
    move |call| call.record.policy.as_mut().unwrap().result_retention_ms = retention_ms
}

#[test]
fn a_call_expires_its_result_retention_after_it_completed_however_it_ended() {
    let (mut by_result, _node) = running();
    let attempt_ref = first(&by_result);
    by_result.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));
    let (mut by_lost_lease, _node) = running();
    let attempt_ref = first(&by_lost_lease);
    by_lost_lease.end_attempt(&attempt_ref, &AttemptEnd::Lost, &Next::Final, ts(200));
    let mut by_cancel = queued();
    by_cancel.cancel(mark(120), ts(120));
    let mut by_failure = queued();
    by_failure.fail(
        &decided(OutcomeCode::NoResponders, ""),
        &Next::Final,
        ts(130),
    );

    assert_eq!(
        [&by_result, &by_lost_lease, &by_cancel, &by_failure]
            .map(|stored| stored.record().expires_at),
        [
            Some(expires_after(150)),
            Some(expires_after(200)),
            Some(expires_after(120)),
            Some(expires_after(130))
        ]
    );
}

#[test]
fn a_call_does_not_expire_before_it_completes() {
    let (stored, _node) = running();

    assert_eq!(stored.record().expires_at, None);
    assert!(!stored.is_expired(ts(i64::MAX)));
}

#[test]
fn a_call_is_expired_from_its_expiry_on() {
    let mut stored = queued();
    stored.cancel(mark(120), ts(120));
    let expires_at = expires_after(120);

    assert!(!stored.is_expired(ts(expires_at.unix_micros() - 1)));
    assert!(stored.is_expired(expires_at));
}

#[test]
fn a_call_retaining_no_result_expires_as_it_completes() {
    let mut stored = admitted(retaining(0));
    stored.cancel(mark(120), ts(120));

    assert_eq!(stored.record().expires_at, Some(ts(120)));
    assert!(stored.is_expired(ts(120)));
}

#[test]
fn a_call_retaining_its_result_beyond_backend_time_never_expires() {
    let mut stored = admitted(retaining(u64::MAX));
    stored.cancel(mark(120), ts(120));

    assert_eq!(stored.record().expires_at, None);
    assert!(!stored.is_expired(ts(i64::MAX)));
}

#[test]
fn the_result_of_an_ok_holds_the_outcome_and_the_response() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));

    assert_eq!(
        stored.result(),
        Some(StoredResult {
            outcome: Some(call_level(&stored, OutcomeCode::Ok, Executed::Yes, 1)),
            payload: b"done".to_vec(),
            branches: Vec::new(),
        })
    );
}

#[test]
fn the_result_of_a_call_ended_without_a_response_holds_only_its_outcome() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);
    stored.complete_result(
        &attempt_ref,
        reported(app_error_result(false)),
        &Next::Final,
        ts(150),
    );

    let outcome = stored.record().outcome;
    assert_eq!(
        stored.result(),
        Some(StoredResult {
            outcome,
            payload: Vec::new(),
            branches: Vec::new(),
        })
    );
}

#[test]
fn a_call_has_no_result_until_it_completes() {
    let (stored, _node) = running();

    assert_eq!(stored.result(), None);
}

#[test]
fn a_dropped_result_is_gone_and_is_dropped_once() {
    let mut stored = queued();
    stored.cancel(mark(120), ts(120));

    assert!(stored.drop_result());
    assert!(!stored.drop_result());
    assert_eq!(stored.result(), None);
    assert_eq!(stored.state(), CallState::Completed);
}

#[test]
fn an_unfinished_call_has_no_result_to_drop() {
    let mut stored = queued();

    assert!(!stored.drop_result());
}

#[test]
fn a_queue_expiry_completes_the_queued_call_with_the_outcome_and_deletes_its_invocation() {
    let mut stored = queued();
    let attempt_ref = first(&stored);
    let source = decided(OutcomeCode::Overloaded, "");

    let effects = stored.expire_queued(&attempt_ref, &source, &Next::Final, ts(QUEUE_EXPIRES_AT));

    assert_eq!(
        effects,
        Some(CallEffects {
            dequeued: Some(QueuedInvocation {
                op: create(),
                group: QueueGroup::Group(group("default")),
                attempt_ref,
            }),
            changed: Some(CallState::Completed),
            ..CallEffects::default()
        })
    );
    let outcome = call_level(&stored, OutcomeCode::Overloaded, Executed::No, 1);
    assert_eq!(
        (
            stored.state(),
            stored.record().outcome,
            stored.record().expires_at
        ),
        (
            CallState::Completed,
            Some(outcome),
            Some(expires_after(QUEUE_EXPIRES_AT))
        )
    );
}

#[test]
fn a_queue_expiry_before_the_invocations_queue_expiry_changes_nothing() {
    let mut stored = queued();
    let attempt_ref = first(&stored);

    let effects = stored.expire_queued(
        &attempt_ref,
        &decided(OutcomeCode::Overloaded, ""),
        &Next::Final,
        ts(QUEUE_EXPIRES_AT - 1),
    );

    assert_eq!(effects, None);
    assert_eq!(stored.state(), CallState::Queued);
}

#[test]
fn a_queue_expiry_once_the_deadline_has_come_changes_nothing() {
    let mut stored = queued();
    let attempt_ref = first(&stored);
    let deadline = stored.deadline();

    let effects = stored.expire_queued(
        &attempt_ref,
        &decided(OutcomeCode::Overloaded, ""),
        &Next::Final,
        deadline,
    );

    assert_eq!(effects, None);
    assert_eq!(stored.state(), CallState::Queued);
}

#[test]
fn a_queue_expiry_of_an_attempt_not_queued_changes_nothing() {
    let (mut running, _node) = running();
    let mut admitted = admitted(|_| {});
    let mut queued = queued();
    let source = decided(OutcomeCode::Overloaded, "");
    let now = ts(QUEUE_EXPIRES_AT);

    assert_eq!(
        running.expire_queued(&first(&running), &source, &Next::Final, now),
        None
    );
    assert_eq!(
        admitted.expire_queued(&first(&admitted), &source, &Next::Final, now),
        None
    );
    let second = attempt(call_id(&queued), 2);
    assert_eq!(
        queued.expire_queued(&second, &source, &Next::Final, now),
        None
    );
    let branch = AttemptRef {
        branch: Branch::Group(group("default")),
        ..first(&queued)
    };
    assert_eq!(
        queued.expire_queued(&branch, &source, &Next::Final, now),
        None
    );
    assert_eq!(
        [running.state(), admitted.state(), queued.state()],
        [CallState::Running, CallState::Admitted, CallState::Queued]
    );
}

#[test]
fn a_summary_lists_the_call_its_identities_times_and_final_outcome() {
    let mut stored = admitted(|call| {
        call.record.tenant = "tenant-a".to_owned();
        call.record.scope = "scope-a".to_owned();
        call.record.client_id = "client-a".to_owned();
    });
    assert_eq!(
        stored.summary(),
        CallSummary {
            call_id: call_id(&stored),
            op: create(),
            state: CallState::Admitted,
            tenant: "tenant-a".to_owned(),
            scope: "scope-a".to_owned(),
            client_id: "client-a".to_owned(),
            admitted_at: ts(0),
            deadline: ts(10_000),
            outcome: None,
        }
    );

    stored.cancel(mark(120), ts(120));

    let summary = stored.summary();
    assert_eq!(
        (summary.state, summary.outcome),
        (
            CallState::Completed,
            Some(call_level(&stored, OutcomeCode::Cancelled, Executed::No, 0))
        )
    );
}

#[test]
fn an_ok_reports_the_call_and_attempt_it_ended() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);

    let (completion, _effects) =
        stored.complete_result(&attempt_ref, reported(ok()), &Next::Final, ts(150));

    assert_eq!(
        completion,
        Completion::Accepted {
            is_final: true,
            moved: Moved {
                made: Made::New,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(0),
                    left: CallState::Running,
                    entered: CallState::Completed,
                    outcome: Some(call_level(&stored, OutcomeCode::Ok, Executed::Yes, 1)),
                },
                attempts: vec![AttemptMove {
                    op: create(),
                    group: group("default"),
                    attempt: attempt_ref,
                    left: AttemptPhase::Running,
                    entered: AttemptPhase::Ended,
                    outcome: Some(of(OutcomeCode::Ok, Executed::Yes)),
                }],
            },
        }
    );
}

#[test]
fn cancelling_a_running_call_reports_its_attempt_starting_to_stop_and_a_repeat_a_replay() {
    let (mut stored, _node) = running();
    let attempt_ref = first(&stored);

    let (first_cancel, _effects) = stored.cancel(mark(150), ts(150));
    let (repeated, repeated_effects) = stored.cancel(mark(160), ts(160));

    assert_eq!(
        first_cancel,
        CancelResult::Stopping {
            call_id: call_id(&stored),
            moved: Moved {
                made: Made::New,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(0),
                    left: CallState::Running,
                    entered: CallState::Running,
                    outcome: None,
                },
                attempts: vec![AttemptMove {
                    op: create(),
                    group: group("default"),
                    attempt: attempt_ref.clone(),
                    left: AttemptPhase::Running,
                    entered: AttemptPhase::Stopping,
                    outcome: None,
                }],
            },
        }
    );
    assert_eq!(
        repeated,
        CancelResult::Stopping {
            call_id: call_id(&stored),
            moved: Moved {
                made: Made::Replay,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(0),
                    left: CallState::Running,
                    entered: CallState::Running,
                    outcome: None,
                },
                attempts: vec![AttemptMove {
                    op: create(),
                    group: group("default"),
                    attempt: attempt_ref,
                    left: AttemptPhase::Stopping,
                    entered: AttemptPhase::Stopping,
                    outcome: None,
                }],
            },
        }
    );
    assert_eq!(repeated_effects, CallEffects::default());
}

#[test]
fn cancelling_a_queued_call_reports_it_finishing_and_a_repeat_a_replay() {
    let mut stored = queued();
    let outcome = call_level(&stored, OutcomeCode::Cancelled, Executed::No, 1);

    let (first_cancel, _effects) = stored.cancel(mark(50), ts(50));
    let (repeated, _effects) = stored.cancel(mark(60), ts(60));

    assert_eq!(
        first_cancel,
        CancelResult::Finished {
            call_id: call_id(&stored),
            outcome: outcome.clone(),
            moved: Moved {
                made: Made::New,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(0),
                    left: CallState::Queued,
                    entered: CallState::Completed,
                    outcome: Some(outcome.clone()),
                },
                attempts: Vec::new(),
            },
        }
    );
    assert_eq!(
        repeated,
        CancelResult::Finished {
            call_id: call_id(&stored),
            outcome: outcome.clone(),
            moved: Moved {
                made: Made::Replay,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(0),
                    left: CallState::Completed,
                    entered: CallState::Completed,
                    outcome: Some(outcome),
                },
                attempts: Vec::new(),
            },
        }
    );
}

mod dedup_settlement {
    use ostrel_backend::types::RecordEffect;

    use super::*;
    use crate::state::dedup::{RecordKey, Settlement};
    use crate::state::test_support::idempotent_call;

    /// The microseconds of test time in the window of an idempotent sample call, admitted at 0.
    const WINDOW_ENDS: i64 = 1_000_000;

    fn running_idempotent() -> StoredCall {
        running_with(|call| *call = idempotent_call(&create(), ts(10_000), 1)).0
    }

    fn ok(text: &'static str) -> ReportedResult {
        reported(AttemptResult::Ok {
            result: Bytes::from_static(text.as_bytes()),
        })
    }

    fn settlement(stored: &StoredCall, effect: RecordEffect, expires_at: i64) -> Settlement {
        Settlement {
            key: RecordKey::of(&create(), &stored.admitted().dedup.unwrap()),
            call_id: call_id(stored),
            effect,
            expires_at: ts(expires_at),
        }
    }

    #[test]
    fn a_call_that_claims_no_record_has_no_settlement() {
        let (mut stored, _) = running();
        let first = first(&stored);
        stored.complete_result(
            &first,
            reported(AttemptResult::Ok {
                result: Bytes::new(),
            }),
            &Next::Final,
            ts(200),
        );

        assert_eq!(stored.dedup_settlement(), None);
    }

    #[test]
    fn a_call_that_has_not_completed_has_no_settlement() {
        assert_eq!(running_idempotent().dedup_settlement(), None);
    }

    #[test]
    fn an_ok_within_the_cache_limit_completes_the_record_cached_until_the_window_ends() {
        let mut stored = running_idempotent();
        let first = first(&stored);

        stored.complete_result(&first, ok("12345678"), &Next::Final, ts(200));

        assert_eq!(
            stored.dedup_settlement(),
            Some(settlement(
                &stored,
                RecordEffect::Complete { cached: true },
                WINDOW_ENDS
            ))
        );
    }

    #[test]
    fn an_ok_over_the_cache_limit_completes_the_record_not_cached() {
        let mut stored = running_idempotent();
        let first = first(&stored);

        stored.complete_result(&first, ok("123456789"), &Next::Final, ts(200));

        assert_eq!(
            stored.dedup_settlement(),
            Some(settlement(
                &stored,
                RecordEffect::Complete { cached: false },
                WINDOW_ENDS
            ))
        );
    }

    #[test]
    fn a_non_retryable_declared_error_completes_the_record_by_the_size_of_its_blob() {
        let mut stored = running_idempotent();
        let first = first(&stored);

        stored.complete_result(
            &first,
            reported(app_error_result(false)),
            &Next::Final,
            ts(200),
        );

        assert_eq!(
            stored.dedup_settlement(),
            Some(settlement(
                &stored,
                RecordEffect::Complete { cached: false },
                WINDOW_ENDS
            )),
            "the blob of the sample error is larger than the cache limit"
        );
    }

    #[test]
    fn a_retryable_declared_error_releases_the_record() {
        let mut stored = running_idempotent();
        let first = first(&stored);

        stored.complete_result(
            &first,
            reported(app_error_result(true)),
            &Next::Final,
            ts(200),
        );

        assert_eq!(
            stored
                .dedup_settlement()
                .map(|settlement| settlement.effect),
            Some(RecordEffect::Release)
        );
    }

    #[test]
    fn a_lost_attempt_releases_the_record() {
        let mut stored = running_idempotent();
        let first = first(&stored);

        stored.end_attempt(&first, &AttemptEnd::Lost, &Next::Final, ts(300));

        assert_eq!(
            stored
                .dedup_settlement()
                .map(|settlement| settlement.effect),
            Some(RecordEffect::Release)
        );
    }

    #[test]
    fn an_unclaimed_call_that_is_cancelled_releases_the_record() {
        let mut stored = admitted(|call| *call = idempotent_call(&create(), ts(10_000), 1));

        stored.cancel(
            CancelMark {
                requested_at: ts(5),
                reason: REASON.to_owned(),
                by: "client-a".to_owned(),
            },
            ts(5),
        );

        assert_eq!(
            stored
                .dedup_settlement()
                .map(|settlement| settlement.effect),
            Some(RecordEffect::Release)
        );
    }

    #[test]
    fn a_call_that_completes_after_its_window_leaves_a_record_that_expires_at_its_completion() {
        let mut stored = running_idempotent();
        let first = first(&stored);

        stored.complete_result(&first, ok("ok"), &Next::Final, ts(WINDOW_ENDS + 7));

        assert_eq!(
            stored.dedup_settlement(),
            Some(settlement(
                &stored,
                RecordEffect::Complete { cached: true },
                WINDOW_ENDS + 7
            ))
        );
    }

    #[test]
    fn a_kept_record_extends_the_calls_expiry_to_its_own_when_the_window_is_longer_than_the_retention()
     {
        let retention_micros = i64::try_from(RESULT_RETENTION_MS).unwrap() * 1_000;
        let mut stored = running_with(|call| {
            *call = idempotent_call(&create(), ts(10_000), 1);
            call.record
                .policy
                .as_mut()
                .unwrap()
                .idempotency
                .as_mut()
                .unwrap()
                .window_ms = RESULT_RETENTION_MS * 2;
        })
        .0;
        let first = first(&stored);

        stored.complete_result(&first, ok("ok"), &Next::Final, ts(200));

        assert_eq!(
            stored.record().expires_at,
            Some(ts(retention_micros * 2)),
            "the call is kept until its record expires"
        );
    }

    #[test]
    fn a_window_shorter_than_the_retention_leaves_the_calls_expiry_alone() {
        let mut stored = running_idempotent();
        let first = first(&stored);

        stored.complete_result(&first, ok("ok"), &Next::Final, ts(200));

        assert_eq!(
            stored.record().expires_at,
            Some(ts(200 + i64::try_from(RESULT_RETENTION_MS).unwrap() * 1_000))
        );
    }

    #[test]
    fn a_released_record_leaves_the_calls_expiry_at_its_retention_whatever_the_window() {
        let mut stored = running_with(|call| {
            *call = idempotent_call(&create(), ts(10_000), 1);
            call.record
                .policy
                .as_mut()
                .unwrap()
                .idempotency
                .as_mut()
                .unwrap()
                .window_ms = RESULT_RETENTION_MS * 2;
        })
        .0;
        let first = first(&stored);

        stored.complete_result(
            &first,
            reported(app_error_result(true)),
            &Next::Final,
            ts(200),
        );

        assert_eq!(
            stored.record().expires_at,
            Some(ts(200 + i64::try_from(RESULT_RETENTION_MS).unwrap() * 1_000))
        );
    }
}

fn number(attempt: u32) -> AttemptNumber {
    AttemptNumber::try_from(attempt).unwrap()
}

fn retryable_failure() -> AttemptResult {
    AttemptResult::Failed {
        detail: "boom".to_owned(),
        detail_code: "BOOM".to_owned(),
    }
}

/// A call whose first attempt timed out at 150 and stopped for a retry due at 500, and whose second attempt was
/// dispatched and claimed on a node of its own at 300.
fn retried_and_running() -> (StoredCall, NodeId, NodeId) {
    let (mut stored, first_node) = running_with(timers(Some(50), None, 0));
    let stop = AttemptStop::TimedOut(Followed::Retry(ts(70_000)));
    stored
        .stop_attempt(&first(&stored), &stop, ts(60_000))
        .unwrap();
    let second_node = NodeId::generate();
    stored.queue(
        number(2),
        QueueGroup::Group(group("default")),
        ts(QUEUE_EXPIRES_AT),
        crate::state::test_support::span(),
        ts(0),
    );
    stored.start(AttemptRecord {
        redelivered: false,
        client_id: "client-a".to_owned(),
        attempt: number(2),
        claimed_at: ts(61_000),
        lease_expires_at: ts(900_000),
        ..claimed(second_node)
    });
    (stored, first_node, second_node)
}

#[test]
fn a_retry_ends_the_attempt_and_sends_the_call_to_backoff_with_the_next_attempt_current() {
    let (mut stored, _node) = running();

    let (completion, effects) = stored.complete_result(
        &first(&stored),
        reported(retryable_failure()),
        &Next::RetryAt(ts(500)),
        ts(150),
    );

    assert!(matches!(
        completion,
        Completion::Accepted {
            is_final: false,
            ..
        }
    ));
    assert_eq!(
        effects,
        CallEffects {
            ended: vec![first(&stored)],
            schedule_retry: Some(ts(500)),
            changed: Some(CallState::Backoff),
            ..CallEffects::default()
        }
    );
    let branch = branch(&stored);
    assert_eq!(
        (
            branch.state,
            branch.current_attempt,
            branch.retries,
            branch.redeliveries
        ),
        (CallState::Backoff, number(2), 1, 0)
    );
    assert!(stored.accepts_dispatch_of(number(2)));
    assert!(!stored.accepts_dispatch_of(number(3)));
}

#[test]
fn only_a_call_that_is_not_claimed_or_backing_off_at_that_attempt_accepts_a_dispatch() {
    assert!(admitted(|_| {}).accepts_dispatch_of(number(1)));
    assert!(!queued().accepts_dispatch_of(number(1)));
    assert!(!running().0.accepts_dispatch_of(number(1)));
}

#[test]
fn a_redelivery_queues_the_next_attempt_in_the_group_of_the_lost_attempt() {
    let (mut stored, _node) = running();

    let effects = stored
        .end_attempt(
            &first(&stored),
            &AttemptEnd::Lost,
            &Next::Redeliver {
                span_id: crate::state::test_support::span(),
                queue_expires_at: ts(900),
            },
            ts(200),
        )
        .unwrap();

    assert_eq!(
        effects,
        CallEffects {
            ended: vec![first(&stored)],
            enqueue: Some(Enqueue {
                invocation: QueuedInvocation {
                    op: create(),
                    group: QueueGroup::Group(group("default")),
                    attempt_ref: attempt(call_id(&stored), 2),
                },
                expires_at: ts(900),
                enqueued_at: ts(200),
                prefer: None,
            }),
            changed: Some(CallState::Queued),
            ..CallEffects::default()
        }
    );
    let branch = branch(&stored);
    assert_eq!(
        (
            branch.state,
            branch.current_attempt,
            branch.retries,
            branch.redeliveries
        ),
        (CallState::Queued, number(2), 0, 1)
    );
}

#[test]
fn a_timeout_with_a_retry_leaves_the_attempt_live_stopping_and_non_current() {
    let (mut stored, node) = running_with(timers(Some(50), None, 0));
    let stop = AttemptStop::TimedOut(Followed::Retry(ts(70_000)));

    let effects = stored
        .stop_attempt(&first(&stored), &stop, ts(60_000))
        .unwrap();

    assert_eq!(
        effects,
        CallEffects {
            stopped: vec![StoppedAttempt {
                attempt_ref: first(&stored),
                stop_grace_due: None,
            }],
            cancels: vec![CancelNotice {
                attempt_ref: first(&stored),
                node_id: node,
                reason: "ATTEMPT_TIMEOUT".to_owned(),
            }],
            schedule_retry: Some(ts(70_000)),
            changed: Some(CallState::Backoff),
            ..CallEffects::default()
        }
    );
    let attempt = only_attempt(&stored);
    assert_eq!((attempt.stopping.is_some(), attempt.ended_at), (true, None));
    assert_eq!(branch(&stored).current_attempt, number(2));
}

#[test]
fn the_first_attempt_to_win_supersedes_the_attempt_still_live() {
    let (mut stored, _first_node, second_node) = retried_and_running();

    let (completion, effects) =
        stored.complete_result(&first(&stored), reported(ok()), &Next::Final, ts(62_000));

    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    let second = attempt(call_id(&stored), 2);
    assert_eq!(effects.ended, vec![first(&stored), second.clone()]);
    assert_eq!(
        effects.cancels,
        vec![CancelNotice {
            attempt_ref: second,
            node_id: second_node,
            reason: "SUPERSEDED".to_owned(),
        }]
    );
    assert_eq!(stored.state(), CallState::Completed);
    assert_eq!(
        branch(&stored)
            .attempts
            .iter()
            .map(|attempt| attempt.outcome.as_ref().map(Outcome::code))
            .collect::<Vec<_>>(),
        vec![Some(OutcomeCode::Ok), Some(OutcomeCode::Cancelled)]
    );
}

#[test]
fn the_end_of_a_non_current_attempt_ends_only_itself_and_a_pending_outcome_waits_for_the_last() {
    let (mut stored, _first_node, _second_node) = retried_and_running();

    let effects = stored
        .end_attempt(
            &first(&stored),
            &AttemptEnd::Lost,
            &Next::Redeliver {
                span_id: crate::state::test_support::span(),
                queue_expires_at: ts(900_000),
            },
            ts(62_000),
        )
        .unwrap();

    assert_eq!(effects.enqueue, None);
    assert_eq!(effects.ended, vec![first(&stored)]);
    assert_eq!(
        (stored.state(), branch(&stored).redeliveries),
        (CallState::Running, 0)
    );
    stored.cancel(mark(310), ts(63_000));
    let (completion, _effects) = stored.complete_result(
        &attempt(call_id(&stored), 2),
        reported(AttemptResult::Cancelled),
        &Next::Final,
        ts(64_000),
    );
    assert!(matches!(
        completion,
        Completion::Accepted { is_final: true, .. }
    ));
    assert_eq!(
        stored.record().outcome.map(|outcome| outcome.code()),
        Some(OutcomeCode::Cancelled)
    );
}

#[test]
fn a_cancel_in_backoff_with_a_live_stopping_attempt_keeps_the_call_running_and_drops_the_retry() {
    let (mut stored, _node) = running_with(timers(Some(50), None, 0));
    let stop = AttemptStop::TimedOut(Followed::Retry(ts(70_000)));
    stored
        .stop_attempt(&first(&stored), &stop, ts(60_000))
        .unwrap();

    let (result, effects) = stored.cancel(mark(61_000), ts(61_000));

    assert!(matches!(result, CancelResult::Stopping { .. }));
    assert!(effects.cancel_retry);
    assert_eq!(stored.state(), CallState::Running);
    assert_eq!(
        branch(&stored)
            .pending_outcome
            .map(|outcome| outcome.code()),
        Some(OutcomeCode::Cancelled)
    );
}

#[test]
fn only_a_call_that_has_not_claimed_its_attempt_retries_before_a_claim() {
    let no_responders = decided(OutcomeCode::NoResponders, "");
    let retry = Next::RetryAt(ts(500));

    let mut admitted_call = admitted(|_| {});
    let effects = admitted_call.fail(&no_responders, &retry, ts(50)).unwrap();
    assert_eq!(effects.schedule_retry, Some(ts(500)));
    assert_eq!(admitted_call.state(), CallState::Backoff);
    assert!(
        admitted_call
            .fail(&no_responders, &Next::RetryAt(ts(600)), ts(60))
            .is_some(),
        "a call that backs off retries again"
    );
    assert_eq!(queued().fail(&no_responders, &retry, ts(50)), None);
    assert_eq!(running().0.fail(&no_responders, &retry, ts(50)), None);
}

#[test]
fn a_queue_expiry_or_a_wait_expiry_with_a_retry_backs_off() {
    let mut stored = queued();
    let effects = stored
        .expire_queued(
            &first(&stored),
            &decided(OutcomeCode::NoResponders, ""),
            &Next::RetryAt(ts(500)),
            ts(QUEUE_EXPIRES_AT),
        )
        .unwrap();
    assert_eq!(
        effects.dequeued,
        Some(QueuedInvocation {
            op: create(),
            group: QueueGroup::Group(group("default")),
            attempt_ref: first(&stored),
        })
    );
    assert_eq!(effects.schedule_retry, Some(ts(500)));
    assert_eq!(stored.state(), CallState::Backoff);

    let mut waiting = admitted(|_| {});
    waiting.wait(ts(50), ts(50));
    let effects = waiting
        .expire_wait(&Next::RetryAt(ts(500)), ts(50))
        .unwrap();
    assert_eq!(effects.schedule_retry, Some(ts(500)));
    assert_eq!(waiting.state(), CallState::Backoff);
}

#[test]
fn the_attempts_a_call_made_are_the_last_attempt_dispatched() {
    let mut stored = admitted(|_| {});
    assert_eq!(attempts_of(&mut stored), 0);
    stored.queue(
        number(3),
        QueueGroup::Group(group("default")),
        ts(QUEUE_EXPIRES_AT),
        crate::state::test_support::span(),
        ts(0),
    );
    assert_eq!(attempts_of(&mut stored), 3);
}

/// The attempts of the outcome of `stored` failed at once.
fn attempts_of(stored: &mut StoredCall) -> u32 {
    stored
        .complete_unclaimed(&decided(OutcomeCode::NoResponders, ""), ts(5))
        .0
        .attempts
}
