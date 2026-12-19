use ostrel_backend::types::{
    AttemptMove, AttemptPhase, CallMove, CallState, Channel, Event, ExpiryKind, ExpirySubject,
    LedTo, Made, Moved, NewCall,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};

use super::*;
use crate::state::outcomes::{DecidedOutcomeError, of_code};
use crate::state::test_support::{
    BEFORE_EXPIRY, CLAIMED_AT, LEASE_ENDS, attempt, create, dispatch_to, drain, due, group,
    new_call, run, ts,
};

fn of_attempt(reason: ResolveReason, attempt_ref: AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt_ref),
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

fn decided(code: OutcomeCode, detail_code: &str) -> Outcome {
    Outcome {
        code: code.into(),
        detail_code: detail_code.to_owned(),
        ..Outcome::default()
    }
}

fn stop(code: OutcomeCode, detail_code: &str) -> Next {
    Next::Stop {
        pending_outcome: decided(code, detail_code),
    }
}

fn fail(code: OutcomeCode) -> ResolveReason {
    ResolveReason::Fail {
        outcome: decided(code, ""),
    }
}

fn state_of(state: &State, call_id: &CallId) -> Option<CallState> {
    state
        .calls
        .record(call_id, BEFORE_EXPIRY)
        .map(|record| record.state)
}

/// A call running since [`CLAIMED_AT`] with an attempt timeout and progress interval of 1 ms, each 1000 µs of
/// test time, and a stop grace of 1 ms.
fn timed_call() -> NewCall {
    let mut call = new_call(&create(), ts(50_000));
    let policy = call.record.policy.as_mut().unwrap();
    policy.attempt_timeout_ms = Some(1);
    policy.progress_interval_ms = Some(1);
    call.record.stop_grace_ms = 1;
    call
}

fn queue_expired(code: OutcomeCode, attempt_ref: AttemptRef) -> Resolve {
    of_attempt(
        ResolveReason::QueueExpired {
            outcome: of_code(code),
        },
        attempt_ref,
        Next::Final,
    )
}

/// A call admitted at 0 and queued in `default` until 50, before its deadline at 1 000.
fn queued_until_50(state: &mut State) -> NewCall {
    let call = new_call(&create(), ts(1_000));
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(50)), ts(0))
        .unwrap();
    call
}

#[test]
fn a_queue_expiry_completes_the_queued_call_with_the_cores_outcome_and_deletes_its_invocation() {
    for code in [OutcomeCode::Overloaded, OutcomeCode::NoResponders] {
        let mut state = State::default();
        let call = queued_until_50(&mut state);
        let mut events = state
            .notifications
            .subscribe(&[Channel::Call(call.call_id)])
            .unwrap();

        let applied = state.resolve(&queue_expired(code, attempt(call.call_id, 1)), ts(50));

        assert!(matches!(applied, Ok(Transition::Applied(_))));
        assert_eq!(
            state
                .calls
                .record(&call.call_id, BEFORE_EXPIRY)
                .and_then(|record| record.outcome)
                .map(|outcome| (outcome.code(), outcome.executed(), outcome.attempts)),
            Some((code, Executed::No, 1))
        );
        assert_eq!(
            drain(&mut events),
            vec![Event::CallChanged {
                call_id: call.call_id,
                state: CallState::Completed,
            }]
        );
        assert_eq!(
            due(&mut state, ExpiryKind::Queue, ts(i64::MAX - 1)),
            Vec::new()
        );
        assert_eq!(
            due(&mut state, ExpiryKind::CallDeadline, ts(i64::MAX - 1)),
            Vec::new()
        );
    }
}

#[test]
fn a_queue_expiry_before_the_queue_expiry_at_the_deadline_or_of_another_attempt_is_stale() {
    let mut state = State::default();
    let call = queued_until_50(&mut state);
    let first = attempt(call.call_id, 1);

    for (resolve, now) in [
        (queue_expired(OutcomeCode::Overloaded, first.clone()), 49),
        (queue_expired(OutcomeCode::Overloaded, first), 1_000),
        (
            queue_expired(OutcomeCode::Overloaded, attempt(call.call_id, 2)),
            50,
        ),
        (
            queue_expired(OutcomeCode::Overloaded, attempt(CallId::generate(), 1)),
            50,
        ),
    ] {
        assert_eq!(state.resolve(&resolve, ts(now)), Ok(Transition::Stale));
    }
    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Queued));
}

#[test]
fn a_queue_expiry_ends_its_attempt_overloaded_or_no_responders_only() {
    let mut state = State::default();
    let call = queued_until_50(&mut state);

    for code in [
        OutcomeCode::DeadlineExceeded,
        OutcomeCode::ResponderLost,
        OutcomeCode::Cancelled,
    ] {
        assert_eq!(
            state.resolve(&queue_expired(code, attempt(call.call_id, 1)), ts(50)),
            Err(ResolveError::NotAQueueExpiryOutcome {
                code: code.as_str_name()
            })
        );
    }
    assert_eq!(
        state.resolve(
            &queue_expired(OutcomeCode::Ok, attempt(call.call_id, 1)),
            ts(50)
        ),
        Err(ResolveError::Outcome(DecidedOutcomeError::ResponderOnly {
            code: "OK"
        }))
    );
    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Queued));
}

#[test]
fn a_queue_expiry_takes_an_attempt_and_next_final() {
    let mut state = State::default();
    let call = queued_until_50(&mut state);
    let reason = || ResolveReason::QueueExpired {
        outcome: of_code(OutcomeCode::Overloaded),
    };

    assert_eq!(
        state.resolve(&of_call(reason(), call.call_id, Next::Final), ts(50)),
        Err(ResolveError::WrongTarget {
            reason: "QueueExpired",
            expected: "an attempt"
        })
    );
    assert_eq!(
        state.resolve(
            &of_attempt(
                reason(),
                attempt(call.call_id, 1),
                Next::Stop {
                    pending_outcome: of_code(OutcomeCode::Overloaded)
                }
            ),
            ts(50)
        ),
        Err(ResolveError::WrongContinuation {
            reason: "QueueExpired",
            expected: "Next::Final or Next::RetryAt"
        })
    );
}

#[test]
fn the_backend_decides_a_collect_itself() {
    let mut state = State::default();
    let resolve = of_call(
        ResolveReason::CollectSatisfied,
        CallId::generate(),
        Next::Final,
    );

    assert_eq!(
        state.resolve(&resolve, ts(0)),
        Err(ResolveError::CollectIsTheBackends)
    );
    assert!(matches!(
        BackendError::from(ResolveError::CollectIsTheBackends),
        BackendError::Invalid { .. }
    ));
}

#[test]
fn a_deadline_applies_to_a_call_and_not_to_one_of_its_branches() {
    let mut state = State::default();
    let call_id = CallId::generate();
    let resolve = Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Branch {
            call_id,
            branch: Branch::Group(group("default")),
            attempt: ostrel_gateway_proto::identifiers::AttemptNumber::FIRST,
        },
        next: Next::Final,
    };

    assert_eq!(
        state.resolve(&resolve, ts(0)),
        Err(ResolveError::WrongTarget {
            reason: "Deadline",
            expected: "a call"
        })
    );
}

#[test]
fn a_stream_end_resolution_of_an_unknown_call_is_stale() {
    let mut state = State::default();

    for reason in [
        ResolveReason::StreamInterrupted { detail_code: None },
        ResolveReason::StreamIdle,
    ] {
        assert_eq!(
            state.resolve(&of_call(reason, CallId::generate(), Next::Final), ts(0)),
            Ok(Transition::Stale)
        );
    }
}

#[test]
fn a_stream_end_resolution_takes_a_call_and_no_continuation_but_final() {
    let mut state = State::default();
    let call_id = CallId::generate();

    for (reason, name) in [
        (
            ResolveReason::StreamInterrupted { detail_code: None },
            "StreamInterrupted",
        ),
        (ResolveReason::StreamIdle, "StreamIdle"),
    ] {
        assert_eq!(
            state.resolve(
                &of_attempt(reason.clone(), attempt(call_id, 1), Next::Final),
                ts(0)
            ),
            Err(ResolveError::WrongTarget {
                reason: name,
                expected: "a call"
            })
        );
        assert_eq!(
            state.resolve(&of_call(reason, call_id, Next::RetryAt(ts(9))), ts(0)),
            Err(ResolveError::WrongContinuation {
                reason: name,
                expected: "Next::Final"
            })
        );
    }
}

#[test]
fn a_resolution_of_the_wrong_target_is_rejected() {
    let mut state = State::default();
    let call_id = CallId::generate();
    let attempt_ref = attempt(call_id, 1);
    let wrong = [
        (
            of_attempt(ResolveReason::Deadline, attempt_ref, Next::Final),
            "Deadline",
            "a call",
        ),
        (
            of_call(ResolveReason::AttemptLost, call_id, Next::Final),
            "AttemptLost",
            "an attempt",
        ),
        (
            of_call(
                ResolveReason::AttemptTimedOut,
                call_id,
                stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
            ),
            "AttemptTimedOut",
            "an attempt",
        ),
        (
            of_call(
                ResolveReason::ProgressMissed,
                call_id,
                stop(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
            ),
            "ProgressMissed",
            "an attempt",
        ),
        (
            of_call(ResolveReason::StopGraceExpired, call_id, Next::Final),
            "StopGraceExpired",
            "an attempt",
        ),
    ];

    for (resolve, reason, expected) in wrong {
        assert_eq!(
            state.resolve(&resolve, ts(0)),
            Err(ResolveError::WrongTarget { reason, expected })
        );
    }
}

#[test]
fn a_resolution_with_the_wrong_continuation_is_rejected() {
    let mut state = State::default();
    let call_id = CallId::generate();
    let attempt_ref = attempt(call_id, 1);
    let held = || stop(OutcomeCode::DeadlineExceeded, "");
    let wrong = [
        (
            of_call(ResolveReason::Deadline, call_id, held()),
            "Deadline",
            "Next::Final",
        ),
        (
            of_attempt(ResolveReason::AttemptLost, attempt_ref.clone(), held()),
            "AttemptLost",
            "Next::Final, Next::RetryAt or Next::Redeliver",
        ),
        (
            of_attempt(ResolveReason::StopGraceExpired, attempt_ref.clone(), held()),
            "StopGraceExpired",
            "Next::Final",
        ),
        (
            of_attempt(
                fail(OutcomeCode::ResponderFailed),
                attempt_ref.clone(),
                held(),
            ),
            "Fail",
            "Next::Final, Next::RetryAt or Next::Redeliver",
        ),
        (
            of_attempt(
                ResolveReason::AttemptTimedOut,
                attempt_ref.clone(),
                Next::Final,
            ),
            "AttemptTimedOut",
            "Next::Stop or Next::StopAndRetryAt",
        ),
        (
            of_attempt(ResolveReason::ProgressMissed, attempt_ref, Next::Final),
            "ProgressMissed",
            "Next::Stop or Next::StopAndRetryAt",
        ),
    ];

    for (resolve, reason, expected) in wrong {
        assert_eq!(
            state.resolve(&resolve, ts(0)),
            Err(ResolveError::WrongContinuation { reason, expected })
        );
    }
}

#[test]
fn a_decided_outcome_must_be_one_the_core_may_decide() {
    let mut state = State::default();
    let attempt_ref = attempt(CallId::generate(), 1);

    assert_eq!(
        state.resolve(
            &of_attempt(fail(OutcomeCode::Ok), attempt_ref.clone(), Next::Final),
            ts(0)
        ),
        Err(ResolveError::Outcome(DecidedOutcomeError::ResponderOnly {
            code: "OK"
        }))
    );
    assert_eq!(
        state.resolve(
            &of_attempt(
                ResolveReason::AttemptTimedOut,
                attempt_ref,
                stop(OutcomeCode::Unspecified, "")
            ),
            ts(0)
        ),
        Err(ResolveError::Outcome(DecidedOutcomeError::Unspecified))
    );
}

#[test]
fn resolve_errors_say_what_is_wrong() {
    assert_eq!(
        ResolveError::NotAQueueExpiryOutcome {
            code: "DEADLINE_EXCEEDED"
        }
        .to_string(),
        "a queue expiry ends its attempt OVERLOADED or NO_RESPONDERS, not DEADLINE_EXCEEDED"
    );
    assert_eq!(
        ResolveError::WrongTarget {
            reason: "Deadline",
            expected: "a call",
        }
        .to_string(),
        "Deadline resolutions apply to a call"
    );
    assert_eq!(
        ResolveError::WrongContinuation {
            reason: "AttemptLost",
            expected: "Next::Final",
        }
        .to_string(),
        "AttemptLost resolutions take Next::Final"
    );
}

#[test]
fn resolve_errors_keep_their_backend_error() {
    let invalid = |error: ResolveError| {
        let BackendError::Invalid { detail } = BackendError::from(error) else {
            panic!("expected an invalid request");
        };
        detail
    };

    assert_eq!(
        invalid(ResolveError::NotAQueueExpiryOutcome { code: "CANCELLED" }),
        "a queue expiry ends its attempt OVERLOADED or NO_RESPONDERS, not CANCELLED"
    );
    assert_eq!(
        invalid(ResolveError::NotStreaming {
            reason: "StreamIdle",
            call_id: CallId::generate()
        })
        .split(" is not a streaming call")
        .nth(1),
        Some(", which StreamIdle resolutions end")
    );
    assert_eq!(
        invalid(ResolveError::WrongTarget {
            reason: "Deadline",
            expected: "a call",
        }),
        "Deadline resolutions apply to a call"
    );
    assert_eq!(
        invalid(ResolveError::Outcome(DecidedOutcomeError::Unspecified)),
        "an outcome the core decides needs an outcome code"
    );
}

#[test]
fn a_lost_lease_completes_the_running_call_once_the_lease_has_ended() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);
    let lost = of_attempt(
        ResolveReason::AttemptLost,
        attempt(call.call_id, 1),
        Next::Final,
    );
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    assert_eq!(
        state.resolve(&lost, ts(LEASE_ENDS - 1)),
        Ok(Transition::Stale)
    );
    assert!(matches!(
        state.resolve(&lost, ts(LEASE_ENDS)),
        Ok(Transition::Applied(_))
    ));

    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Completed));
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        }]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptLease, ts(LEASE_ENDS)),
        Vec::new()
    );
}

#[test]
fn an_attempt_timeout_stops_the_attempt_and_tells_its_node() {
    let mut state = State::default();
    let call = timed_call();
    let responder = run(&mut state, &call);
    let attempt_ref = attempt(call.call_id, 1);
    let mut node = state
        .notifications
        .subscribe(&[Channel::Node(responder.node_id)])
        .unwrap();
    let timed_out_at = CLAIMED_AT + 1_000;
    let timed_out = of_attempt(
        ResolveReason::AttemptTimedOut,
        attempt_ref.clone(),
        stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
    );

    assert_eq!(
        state.resolve(&timed_out, ts(timed_out_at - 1)),
        Ok(Transition::Stale)
    );
    assert!(matches!(
        state.resolve(&timed_out, ts(timed_out_at)),
        Ok(Transition::Applied(_))
    ));

    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Running));
    assert_eq!(
        drain(&mut node),
        vec![Event::CancelAttempt {
            attempt: attempt_ref.clone(),
            reason: "ATTEMPT_TIMEOUT".to_owned(),
        }]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptTimeout, ts(timed_out_at)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::Progress, ts(timed_out_at)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::StopGrace, ts(timed_out_at + 1_000)),
        vec![ExpirySubject::Attempt(attempt_ref)]
    );
}

#[test]
fn missed_progress_stops_the_attempt_once_due() {
    let mut state = State::default();
    let call = timed_call();
    run(&mut state, &call);
    let missed = of_attempt(
        ResolveReason::ProgressMissed,
        attempt(call.call_id, 1),
        stop(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
    );

    assert_eq!(
        state.resolve(&missed, ts(CLAIMED_AT + 999)),
        Ok(Transition::Stale)
    );
    assert!(matches!(
        state.resolve(&missed, ts(CLAIMED_AT + 1_000)),
        Ok(Transition::Applied(_))
    ));
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .and_then(|record| record.branches.into_iter().next())
            .and_then(|branch| branch.pending_outcome)
            .map(|outcome| outcome.detail_code),
        Some("PROGRESS_TIMEOUT".to_owned())
    );
}

#[test]
fn an_ended_stop_grace_completes_the_call_with_its_pending_outcome() {
    let mut state = State::default();
    let call = timed_call();
    run(&mut state, &call);
    let attempt_ref = attempt(call.call_id, 1);
    state
        .resolve(
            &of_attempt(
                ResolveReason::ProgressMissed,
                attempt_ref.clone(),
                stop(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
            ),
            ts(CLAIMED_AT + 1_000),
        )
        .unwrap();
    let grace_ended = of_attempt(ResolveReason::StopGraceExpired, attempt_ref, Next::Final);

    assert_eq!(
        state.resolve(&grace_ended, ts(CLAIMED_AT + 1_999)),
        Ok(Transition::Stale)
    );
    assert!(matches!(
        state.resolve(&grace_ended, ts(CLAIMED_AT + 2_000)),
        Ok(Transition::Applied(_))
    ));
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .and_then(|record| record.outcome)
            .map(|outcome| (outcome.code(), outcome.detail_code)),
        Some((OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT".to_owned()))
    );
    assert_eq!(
        due(&mut state, ExpiryKind::StopGrace, ts(CLAIMED_AT + 2_000)),
        Vec::new()
    );
}

#[test]
fn a_failure_of_an_admitted_call_completes_it_and_publishes() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    state.admit(call.clone(), ts(0)).unwrap();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let failed = state.resolve(
        &Resolve {
            reason: fail(OutcomeCode::NoResponders),
            target: ResolveTarget::Unclaimed {
                call_id: call.call_id,
                attempt: AttemptNumber::FIRST,
            },
            next: Next::Final,
        },
        ts(1),
    );

    assert!(matches!(failed, Ok(Transition::Applied(_))));
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        }]
    );
    assert_eq!(due(&mut state, ExpiryKind::Dispatch, ts(5_000)), Vec::new());
}

#[test]
fn a_failure_of_an_unknown_call_or_attempt_is_stale() {
    let mut state = State::default();
    let call_id = CallId::generate();

    assert_eq!(
        state.resolve(
            &of_call(fail(OutcomeCode::Internal), call_id, Next::Final),
            ts(1)
        ),
        Ok(Transition::Stale)
    );
    assert_eq!(
        state.resolve(
            &of_attempt(
                fail(OutcomeCode::ResponderFailed),
                attempt(call_id, 1),
                Next::Final
            ),
            ts(1)
        ),
        Ok(Transition::Stale)
    );
}

#[test]
fn a_failure_of_an_attempt_completes_its_call() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);

    let failed = state.resolve(
        &of_attempt(
            fail(OutcomeCode::ResponderFailed),
            attempt(call.call_id, 1),
            Next::Final,
        ),
        ts(20),
    );

    assert!(matches!(failed, Ok(Transition::Applied(_))));
    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Completed));
}

#[test]
fn a_lost_attempt_reports_the_attempt_and_call_it_ended() {
    let mut state = State::default();
    let call = new_call(&create(), ts(1_000));
    run(&mut state, &call);

    let lost = state
        .resolve(
            &of_attempt(
                ResolveReason::AttemptLost,
                attempt(call.call_id, 1),
                Next::Final,
            ),
            ts(LEASE_ENDS),
        )
        .unwrap();

    let outcome = |attempts| Outcome {
        code: OutcomeCode::ResponderLost.into(),
        executed: Executed::Unknown.into(),
        attempts,
        call_id: if attempts == 0 {
            String::new()
        } else {
            call.call_id.to_string()
        },
        ..Outcome::default()
    };
    assert_eq!(
        lost,
        Transition::Applied(Moved {
            made: Made::New,
            call: CallMove {
                sampled: false,
                trace_id: None,
                led_to: LedTo::Nothing,
                op: create(),
                exchange_pattern:
                    ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse,
                admitted_at: ts(0),
                left: CallState::Running,
                entered: CallState::Completed,
                outcome: Some(outcome(1)),
            },
            attempts: vec![AttemptMove {
                op: create(),
                group: group("default"),
                attempt: attempt(call.call_id, 1),
                left: AttemptPhase::Running,
                entered: AttemptPhase::Ended,
                outcome: Some(outcome(0)),
            }],
        })
    );
}

/// A call admitted at 0, waiting until 300 and due at 1 000.
fn waiting_until_300(state: &mut State) -> NewCall {
    let call = new_call(&create(), ts(1_000));
    state.admit(call.clone(), ts(0)).unwrap();
    state.wait(&call.call_id, ts(300), None, ts(0)).unwrap();
    call
}

#[test]
fn a_wait_expiry_completes_the_waiting_call_no_responders_executed_no_and_removes_its_entries() {
    let mut state = State::default();
    let call = waiting_until_300(&mut state);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let applied = state
        .resolve(
            &of_call(ResolveReason::WaitExpired, call.call_id, Next::Final),
            ts(300),
        )
        .unwrap();

    let outcome = state
        .calls
        .record(&call.call_id, BEFORE_EXPIRY)
        .and_then(|record| record.outcome)
        .unwrap();
    assert_eq!(
        (outcome.code(), outcome.executed(), outcome.attempts),
        (OutcomeCode::NoResponders, Executed::No, 0)
    );
    assert_eq!(
        applied,
        Transition::Applied(Moved {
            made: Made::New,
            call: CallMove {
                sampled: false,
                trace_id: None,
                led_to: LedTo::Nothing,
                op: create(),
                exchange_pattern:
                    ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse,
                admitted_at: ts(0),
                left: CallState::Waiting,
                entered: CallState::Completed,
                outcome: Some(outcome),
            },
            attempts: Vec::new(),
        })
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        }]
    );
    for kind in [ExpiryKind::Wait, ExpiryKind::CallDeadline] {
        assert_eq!(due(&mut state, kind, ts(10_000)), Vec::new(), "{kind:?}");
    }
}

#[test]
fn a_wait_expiry_before_the_end_of_the_wait_or_at_the_deadline_is_stale() {
    let mut state = State::default();
    let call = waiting_until_300(&mut state);
    let expiry = of_call(ResolveReason::WaitExpired, call.call_id, Next::Final);

    assert_eq!(state.resolve(&expiry, ts(299)), Ok(Transition::Stale));
    assert_eq!(state.resolve(&expiry, ts(1_000)), Ok(Transition::Stale));
    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Waiting));
    assert_eq!(
        due(&mut state, ExpiryKind::Wait, ts(300)),
        vec![ExpirySubject::Call(call.call_id)],
        "a stale expiry leaves the entry to its reaper"
    );
}

#[test]
fn a_wait_expiry_of_a_call_that_does_not_wait_or_is_gone_is_stale() {
    let mut state = State::default();
    let admitted = new_call(&create(), ts(1_000));
    state.admit(admitted.clone(), ts(0)).unwrap();
    let queued = queued_until_50(&mut state);
    let expiry = |call_id| of_call(ResolveReason::WaitExpired, call_id, Next::Final);

    for call_id in [admitted.call_id, queued.call_id, CallId::generate()] {
        assert_eq!(
            state.resolve(&expiry(call_id), ts(500)),
            Ok(Transition::Stale)
        );
    }
    assert_eq!(
        state_of(&state, &admitted.call_id),
        Some(CallState::Admitted)
    );
    assert_eq!(state_of(&state, &queued.call_id), Some(CallState::Queued));
}

#[test]
fn a_wait_expiry_takes_a_call_and_next_final() {
    let mut state = State::default();
    let call = waiting_until_300(&mut state);

    assert_eq!(
        state.resolve(
            &of_attempt(
                ResolveReason::WaitExpired,
                attempt(call.call_id, 1),
                Next::Final
            ),
            ts(300)
        ),
        Err(ResolveError::WrongTarget {
            reason: "WaitExpired",
            expected: "a call"
        })
    );
    assert_eq!(
        state.resolve(
            &of_call(
                ResolveReason::WaitExpired,
                call.call_id,
                stop(OutcomeCode::NoResponders, "")
            ),
            ts(300)
        ),
        Err(ResolveError::WrongContinuation {
            reason: "WaitExpired",
            expected: "Next::Final or Next::RetryAt"
        })
    );
    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Waiting));
}

#[test]
fn a_stream_interruption_with_an_empty_detail_code_is_refused_before_its_call_is_looked_up() {
    let mut state = State::default();

    assert_eq!(
        state.resolve(
            &of_call(
                ResolveReason::StreamInterrupted {
                    detail_code: Some(String::new())
                },
                CallId::generate(),
                Next::Final
            ),
            ts(0)
        ),
        Err(ResolveError::EmptyDetailCode)
    );
}

#[test]
fn a_stream_interruption_names_its_detail_code_in_the_outcome_it_decides() {
    assert_eq!(
        StreamEnd::Interrupted {
            detail_code: Some("SEQ_GAP".to_owned())
        }
        .outcome()
        .detail_code,
        "SEQ_GAP"
    );
    assert_eq!(
        StreamEnd::Interrupted { detail_code: None }
            .outcome()
            .detail_code,
        ""
    );
}
