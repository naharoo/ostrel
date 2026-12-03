use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch};
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use super::*;
use crate::error::{RedisBackendError, UnsupportedFeature};
use crate::outcomes::{DecidedOutcomeError, encoded_details};
use crate::test_support::ts;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn attempt() -> AttemptRef {
    AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(2).unwrap(),
    }
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn decided(code: OutcomeCode, detail_code: &str) -> Outcome {
    Outcome {
        code: code.into(),
        detail_code: detail_code.to_owned(),
        ..Outcome::default()
    }
}

fn details(detail_code: &str) -> Vec<u8> {
    encoded_details(&decided(OutcomeCode::Unspecified, detail_code))
}

fn of_attempt(reason: ResolveReason, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt()),
        next,
    }
}

fn of_call(reason: ResolveReason, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Call(call_id()),
        next,
    }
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

fn args_of(resolve: &Resolve) -> ScriptArgs {
    Resolving::new(resolve).unwrap().args()
}

/// The arguments of a resolution: what it is, its target, the outcome it brings and the stop reason it gives.
fn expected_args(
    kind: &str,
    target: (&str, &str),
    outcome: (&str, &[u8], &str),
    reason: &str,
) -> ScriptArgs {
    ScriptArgs::new()
        .text(kind)
        .text(CALL)
        .text(target.0)
        .text(target.1)
        .text(outcome.0)
        .bytes(outcome.1)
        .text(outcome.2)
        .text(reason)
}

#[test]
fn the_deadline_of_a_call_brings_deadline_exceeded_and_stops_for_deadline() {
    assert_eq!(
        args_of(&of_call(ResolveReason::Deadline, Next::Final)),
        expected_args(
            "deadline",
            ("", ""),
            ("DEADLINE_EXCEEDED", &[], ""),
            "DEADLINE"
        )
    );
}

#[test]
fn a_failure_of_a_call_brings_its_outcome_and_stops_for_its_code() {
    assert_eq!(
        args_of(&of_call(
            fail(OutcomeCode::Internal, "KEY_UNAVAILABLE"),
            Next::Final
        )),
        expected_args(
            "fail_call",
            ("", ""),
            ("INTERNAL", &details("KEY_UNAVAILABLE"), ""),
            "INTERNAL"
        )
    );
}

#[test]
fn an_attempt_ended_without_its_result_did_execute_or_not_unknowably() {
    let cases = [
        (
            of_attempt(ResolveReason::AttemptLost, Next::Final),
            expected_args(
                "attempt_lost",
                ("", "2"),
                ("RESPONDER_LOST", &[], "UNKNOWN"),
                "",
            ),
        ),
        (
            of_attempt(ResolveReason::StopGraceExpired, Next::Final),
            expected_args("stop_grace_ended", ("", "2"), ("", &[], "UNKNOWN"), ""),
        ),
        (
            of_attempt(
                fail(OutcomeCode::ResponderFailed, "DRAIN_TIMEOUT"),
                Next::Final,
            ),
            expected_args(
                "fail_attempt",
                ("", "2"),
                ("RESPONDER_FAILED", &details("DRAIN_TIMEOUT"), "UNKNOWN"),
                "",
            ),
        ),
    ];

    for (resolve, args) in cases {
        assert_eq!(args_of(&resolve), args, "{resolve:?}");
    }
}

#[test]
fn a_timer_of_an_attempt_brings_its_pending_outcome_and_stops_for_the_timer() {
    let cases = [
        (
            of_attempt(
                ResolveReason::AttemptTimedOut,
                stop(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
            ),
            expected_args(
                "attempt_timed_out",
                ("", "2"),
                ("DEADLINE_EXCEEDED", &details("ATTEMPT_TIMEOUT"), ""),
                "ATTEMPT_TIMEOUT",
            ),
        ),
        (
            of_attempt(
                ResolveReason::ProgressMissed,
                stop(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
            ),
            expected_args(
                "progress_missed",
                ("", "2"),
                ("RESPONDER_FAILED", &details("PROGRESS_TIMEOUT"), ""),
                "PROGRESS_TIMEOUT",
            ),
        ),
    ];

    for (resolve, args) in cases {
        assert_eq!(args_of(&resolve), args, "{resolve:?}");
    }
}

#[test]
fn an_attempt_of_a_branch_is_sent_with_its_branch() {
    let resolve = Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(AttemptRef {
            branch: Branch::Group("blue".parse().unwrap()),
            ..attempt()
        }),
        next: Next::Final,
    };

    assert_eq!(
        args_of(&resolve),
        expected_args(
            "attempt_lost",
            ("blue", "2"),
            ("RESPONDER_LOST", &[], "UNKNOWN"),
            ""
        )
    );
}

#[test]
fn a_queue_expiry_is_not_implemented_yet() {
    let resolve = of_attempt(
        ResolveReason::QueueExpired {
            outcome: Outcome::default(),
        },
        Next::Final,
    );

    let error = Resolving::new(&resolve).unwrap_err();

    assert_eq!(
        error,
        ResolveError::NotImplemented {
            reason: "QueueExpired"
        }
    );
    assert_eq!(
        internal(&BackendError::from(error)),
        &RedisBackendError::NotImplemented { method: "resolve" }
    );
}

#[test]
fn resolutions_beyond_the_core_loop_are_unsupported() {
    let lost = |next| of_attempt(ResolveReason::AttemptLost, next);
    let beyond = [
        (
            of_call(ResolveReason::WaitExpired, Next::Final),
            UnsupportedFeature::Waiting,
        ),
        (
            of_call(ResolveReason::CollectSatisfied, Next::Final),
            UnsupportedFeature::Broadcast,
        ),
        (
            of_call(ResolveReason::StreamInterrupted, Next::Final),
            UnsupportedFeature::Streams,
        ),
        (
            of_call(ResolveReason::StreamIdle, Next::Final),
            UnsupportedFeature::Streams,
        ),
        (
            Resolve {
                reason: ResolveReason::Deadline,
                target: ResolveTarget::Branch {
                    call_id: call_id(),
                    branch: Branch::Group("blue".parse().unwrap()),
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
        let error = Resolving::new(&resolve).unwrap_err();

        assert_eq!(error, ResolveError::Unsupported { feature }, "{resolve:?}");
        assert_eq!(
            internal(&BackendError::from(error)),
            &RedisBackendError::Unsupported { feature }
        );
    }
}

#[test]
fn a_reason_with_a_target_it_does_not_take_is_refused() {
    let cases = [
        (
            of_attempt(ResolveReason::Deadline, Next::Final),
            ResolveError::WrongTarget {
                reason: "Deadline",
                expected: "a call",
            },
        ),
        (
            of_call(ResolveReason::AttemptLost, Next::Final),
            ResolveError::WrongTarget {
                reason: "AttemptLost",
                expected: "an attempt",
            },
        ),
        (
            of_call(ResolveReason::StopGraceExpired, Next::Final),
            ResolveError::WrongTarget {
                reason: "StopGraceExpired",
                expected: "an attempt",
            },
        ),
        (
            of_call(
                ResolveReason::AttemptTimedOut,
                stop(OutcomeCode::DeadlineExceeded, ""),
            ),
            ResolveError::WrongTarget {
                reason: "AttemptTimedOut",
                expected: "an attempt",
            },
        ),
        (
            of_call(
                ResolveReason::ProgressMissed,
                stop(OutcomeCode::ResponderFailed, ""),
            ),
            ResolveError::WrongTarget {
                reason: "ProgressMissed",
                expected: "an attempt",
            },
        ),
    ];

    for (resolve, error) in cases {
        assert_eq!(Resolving::new(&resolve).unwrap_err(), error, "{resolve:?}");
    }
}

#[test]
fn a_reason_with_a_continuation_it_does_not_take_is_refused() {
    let final_only = |reason| ResolveError::WrongContinuation {
        reason,
        expected: "Next::Final",
    };
    let stop_only = |reason| ResolveError::WrongContinuation {
        reason,
        expected: "Next::Stop",
    };
    let pending = || stop(OutcomeCode::DeadlineExceeded, "");
    let cases = [
        (
            of_call(ResolveReason::Deadline, pending()),
            final_only("Deadline"),
        ),
        (
            of_call(fail(OutcomeCode::Internal, ""), pending()),
            final_only("Fail"),
        ),
        (
            of_attempt(ResolveReason::AttemptLost, pending()),
            final_only("AttemptLost"),
        ),
        (
            of_attempt(ResolveReason::StopGraceExpired, pending()),
            final_only("StopGraceExpired"),
        ),
        (
            of_attempt(ResolveReason::AttemptTimedOut, Next::Final),
            stop_only("AttemptTimedOut"),
        ),
        (
            of_attempt(ResolveReason::ProgressMissed, Next::Final),
            stop_only("ProgressMissed"),
        ),
    ];

    for (resolve, error) in cases {
        assert_eq!(Resolving::new(&resolve).unwrap_err(), error, "{resolve:?}");
    }
}

#[test]
fn an_outcome_the_core_cannot_decide_is_refused() {
    let cases = [
        (
            of_call(fail(OutcomeCode::Ok, ""), Next::Final),
            DecidedOutcomeError::ResponderOnly { code: "OK" },
        ),
        (
            of_attempt(fail(OutcomeCode::AppError, ""), Next::Final),
            DecidedOutcomeError::ResponderOnly { code: "APP_ERROR" },
        ),
        (
            of_attempt(
                ResolveReason::AttemptTimedOut,
                stop(OutcomeCode::Unspecified, ""),
            ),
            DecidedOutcomeError::Unspecified,
        ),
        (
            of_attempt(
                ResolveReason::ProgressMissed,
                Next::Stop {
                    pending_outcome: Outcome {
                        code: 99,
                        ..Outcome::default()
                    },
                },
            ),
            DecidedOutcomeError::Unknown { value: 99 },
        ),
    ];

    for (resolve, error) in cases {
        assert_eq!(
            Resolving::new(&resolve).unwrap_err(),
            ResolveError::Outcome(error),
            "{resolve:?}"
        );
    }
}

#[test]
fn a_refused_resolution_is_an_invalid_request_saying_why() {
    let cases = [
        (
            ResolveError::WrongTarget {
                reason: "Deadline",
                expected: "a call",
            },
            "Deadline resolutions apply to a call",
        ),
        (
            ResolveError::WrongContinuation {
                reason: "AttemptTimedOut",
                expected: "Next::Stop",
            },
            "AttemptTimedOut resolutions take Next::Stop",
        ),
        (
            ResolveError::Outcome(DecidedOutcomeError::Unspecified),
            "an outcome the core decides needs an outcome code",
        ),
    ];

    for (error, detail) in cases {
        let BackendError::Invalid { detail: refused } = BackendError::from(error) else {
            panic!("expected an invalid request");
        };
        assert_eq!(refused, detail);
    }
}

#[test]
fn a_resolution_is_applied_or_stale() {
    for (tag, expected) in [
        ("applied", Transition::Applied),
        ("stale", Transition::Stale),
    ] {
        assert_eq!(transition(Value::Array(vec![text(tag)])).unwrap(), expected);
    }
}

#[test]
fn an_unknown_resolve_outcome_is_unexpected() {
    let error = transition(Value::Array(vec![text("stopped")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "resolve",
            expected: "a known reply tag",
            found: "bulk-string('\"stopped\"')".to_owned(),
        }
    );
}
