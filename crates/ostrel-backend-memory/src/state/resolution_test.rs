use ostrel_backend::types::{CallState, Channel, Event, ExpiryKind, ExpirySubject, NewCall};
use ostrel_proto::identifiers::{Branch, CallId};
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::*;
use crate::state::outcomes::{DecidedOutcomeError, of_code};
use crate::state::test_support::{
    CLAIMED_AT, LEASE_ENDS, attempt, create, drain, due, group, new_call, run, ts,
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
    state.calls.record(call_id).map(|record| record.state)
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

#[test]
fn a_queue_expiry_is_not_implemented_yet() {
    let mut state = State::default();
    let resolve = of_attempt(
        ResolveReason::QueueExpired {
            outcome: of_code(OutcomeCode::Overloaded),
        },
        attempt(CallId::generate(), 1),
        Next::Final,
    );

    assert_eq!(
        state.resolve(&resolve, ts(0)),
        Err(ResolveError::NotImplemented {
            reason: "QueueExpired"
        })
    );
}

#[test]
fn resolutions_beyond_the_core_loop_are_unsupported() {
    let mut state = State::default();
    let call_id = CallId::generate();
    let lost = |next| of_attempt(ResolveReason::AttemptLost, attempt(call_id, 1), next);
    let beyond = [
        (
            of_call(ResolveReason::WaitExpired, call_id, Next::Final),
            UnsupportedFeature::Waiting,
        ),
        (
            of_call(ResolveReason::CollectSatisfied, call_id, Next::Final),
            UnsupportedFeature::Broadcast,
        ),
        (
            of_call(ResolveReason::StreamInterrupted, call_id, Next::Final),
            UnsupportedFeature::Streams,
        ),
        (
            of_call(ResolveReason::StreamIdle, call_id, Next::Final),
            UnsupportedFeature::Streams,
        ),
        (
            Resolve {
                reason: ResolveReason::Deadline,
                target: ResolveTarget::Branch {
                    call_id,
                    branch: Branch::Group(group("default")),
                },
                next: Next::Final,
            },
            UnsupportedFeature::Broadcast,
        ),
        (lost(Next::RetryAt(ts(100))), UnsupportedFeature::Retries),
        (
            lost(Next::Redeliver {
                queue_expires_at: ts(100),
            }),
            UnsupportedFeature::Retries,
        ),
        (
            lost(Next::StopAndRetryAt(ts(100))),
            UnsupportedFeature::Retries,
        ),
    ];

    for (resolve, feature) in beyond {
        assert_eq!(
            state.resolve(&resolve, ts(0)),
            Err(ResolveError::Unsupported { feature }),
            "{resolve:?}"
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
            "Next::Final",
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
            "Next::Final",
        ),
        (
            of_attempt(
                ResolveReason::AttemptTimedOut,
                attempt_ref.clone(),
                Next::Final,
            ),
            "AttemptTimedOut",
            "Next::Stop",
        ),
        (
            of_attempt(ResolveReason::ProgressMissed, attempt_ref, Next::Final),
            "ProgressMissed",
            "Next::Stop",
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
        ResolveError::NotImplemented {
            reason: "QueueExpired"
        }
        .to_string(),
        "the memory backend does not resolve QueueExpired yet"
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
    let internal = |error: ResolveError| {
        let BackendError::Internal { source } = BackendError::from(error) else {
            panic!("expected an internal error");
        };
        source.downcast_ref::<MemoryBackendError>().copied()
    };
    let invalid = |error: ResolveError| {
        let BackendError::Invalid { detail } = BackendError::from(error) else {
            panic!("expected an invalid request");
        };
        detail
    };

    assert_eq!(
        internal(ResolveError::NotImplemented {
            reason: "QueueExpired"
        }),
        Some(MemoryBackendError::NotImplemented { method: "resolve" })
    );
    assert_eq!(
        internal(ResolveError::Unsupported {
            feature: UnsupportedFeature::Retries
        }),
        Some(MemoryBackendError::Unsupported {
            feature: UnsupportedFeature::Retries
        })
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
    assert_eq!(
        state.resolve(&lost, ts(LEASE_ENDS)),
        Ok(Transition::Applied)
    );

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
    assert_eq!(
        state.resolve(&timed_out, ts(timed_out_at)),
        Ok(Transition::Applied)
    );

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
    assert_eq!(
        state.resolve(&missed, ts(CLAIMED_AT + 1_000)),
        Ok(Transition::Applied)
    );
    assert_eq!(
        state
            .calls
            .record(&call.call_id)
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
    assert_eq!(
        state.resolve(&grace_ended, ts(CLAIMED_AT + 2_000)),
        Ok(Transition::Applied)
    );
    assert_eq!(
        state
            .calls
            .record(&call.call_id)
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
        &of_call(fail(OutcomeCode::NoResponders), call.call_id, Next::Final),
        ts(1),
    );

    assert_eq!(failed, Ok(Transition::Applied));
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

    assert_eq!(failed, Ok(Transition::Applied));
    assert_eq!(state_of(&state, &call.call_id), Some(CallState::Completed));
}
