use ostrel_backend::types::{AttemptMove, AttemptPhase, CallMove, CallState, LedTo, Made, Moved};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::error::RedisBackendError;
use crate::outcomes::{DecidedOutcomeError, encoded_details};
use crate::test_support::{CREATE, MOVED_ADMITTED_AT, MOVED_GROUP, create, moved_group, ts};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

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

#[cfg(feature = "step-log")]
#[test]
fn a_resolution_is_traced_by_the_call_it_resolves_whatever_its_target() {
    let of_call = of_call(fail(OutcomeCode::Internal, "x"), Next::Final);
    let of_attempt = of_attempt(fail(OutcomeCode::Internal, "x"), Next::Final);

    assert_eq!(args_of(&of_call).step_ids(), [CALL]);
    assert_eq!(args_of(&of_attempt).step_ids(), [CALL]);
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
        .text(
            if kind == "attempt_timed_out" || kind == "progress_missed" {
                "stop"
            } else {
                "final"
            },
        )
        .text("")
        .text("")
        .text("")
        .text("")
}

fn reselected(group: &str, queue_expires_at: i64) -> ResolveReason {
    ResolveReason::QueueReselected {
        group: group.parse().unwrap(),
        queue_expires_at: ts(queue_expires_at),
    }
}

#[test]
fn a_reselection_brings_the_group_and_the_queue_expiry_and_no_outcome() {
    assert_eq!(
        args_of(&of_attempt(reselected("beta", 9_000_000), Next::Final)),
        ScriptArgs::new()
            .text("reselect")
            .text(CALL)
            .text("")
            .text(2)
            .text("")
            .bytes(&[])
            .text("")
            .text("")
            .text("final")
            .text("")
            .text("")
            .text("beta")
            .text(ts(9_000_000))
    );
}

#[test]
fn a_reselection_of_a_branch_a_continuation_or_a_target_that_is_not_an_attempt_is_refused() {
    let branch = AttemptRef {
        branch: Branch::Group("alpha".parse().unwrap()),
        ..attempt()
    };
    let of_branch = Resolve {
        reason: reselected("beta", 9_000_000),
        target: ResolveTarget::Attempt(branch.clone()),
        next: Next::Final,
    };

    assert_eq!(
        Resolving::new(&of_branch).unwrap_err(),
        ResolveError::ReselectedBranch {
            branch: branch.branch
        }
    );
    assert_eq!(
        Resolving::new(&of_attempt(
            reselected("beta", 9_000_000),
            Next::RetryAt(ts(1))
        ))
        .unwrap_err(),
        ResolveError::WrongContinuation {
            reason: "QueueReselected",
            expected: FINAL
        }
    );
    assert_eq!(
        Resolving::new(&of_call(reselected("beta", 9_000_000), Next::Final)).unwrap_err(),
        ResolveError::WrongTarget {
            reason: "QueueReselected",
            expected: AN_ATTEMPT
        }
    );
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
fn a_failure_of_an_unclaimed_attempt_names_the_attempt_it_is_for() {
    let resolve = Resolve {
        reason: fail(OutcomeCode::NoResponders, ""),
        target: ResolveTarget::Unclaimed {
            call_id: call_id(),
            attempt: AttemptNumber::try_from(3).unwrap(),
        },
        next: Next::Final,
    };

    assert_eq!(
        args_of(&resolve),
        expected_args(
            "fail_unclaimed",
            ("", "3"),
            ("NO_RESPONDERS", &details(""), ""),
            "NO_RESPONDERS"
        )
    );
}

#[test]
fn only_a_failure_applies_to_an_unclaimed_attempt() {
    for reason in [ResolveReason::Deadline, ResolveReason::WaitExpired] {
        let resolve = Resolve {
            reason,
            target: ResolveTarget::Unclaimed {
                call_id: call_id(),
                attempt: AttemptNumber::FIRST,
            },
            next: Next::Final,
        };

        assert!(
            matches!(
                Resolving::new(&resolve),
                Err(ResolveError::WrongTarget {
                    expected: A_CALL,
                    ..
                })
            ),
            "{resolve:?}"
        );
    }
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

fn queue_expired(code: OutcomeCode, detail_code: &str) -> ResolveReason {
    ResolveReason::QueueExpired {
        outcome: decided(code, detail_code),
    }
}

#[test]
fn a_queue_expiry_of_an_attempt_brings_the_cores_outcome_and_stops_nothing() {
    let cases = [
        (OutcomeCode::Overloaded, "OVERLOADED"),
        (OutcomeCode::NoResponders, "NO_RESPONDERS"),
    ];

    for (code, name) in cases {
        assert_eq!(
            args_of(&of_attempt(queue_expired(code, "QUEUE_FULL"), Next::Final)),
            expected_args(
                "queue_expired",
                ("", "2"),
                (name, &details("QUEUE_FULL"), ""),
                ""
            ),
            "{name}"
        );
    }
}

#[test]
fn a_queue_expiry_ends_only_with_overloaded_or_no_responders() {
    let others = [
        OutcomeCode::Rejected,
        OutcomeCode::Throttled,
        OutcomeCode::Unavailable,
        OutcomeCode::ResponderLost,
        OutcomeCode::ResponderFailed,
        OutcomeCode::DeadlineExceeded,
        OutcomeCode::Cancelled,
        OutcomeCode::StreamInterrupted,
        OutcomeCode::Incomplete,
        OutcomeCode::IdempotencyConflict,
        OutcomeCode::ResultExpired,
        OutcomeCode::Internal,
    ];

    for code in others {
        let error = Resolving::new(&of_attempt(queue_expired(code, ""), Next::Final)).unwrap_err();

        assert_eq!(
            error,
            ResolveError::NotAQueueExpiryOutcome {
                code: code.as_str_name()
            }
        );
        let BackendError::Invalid { detail } = BackendError::from(error) else {
            panic!("a queue expiry with {code:?} is an invalid request");
        };
        assert_eq!(
            detail,
            format!(
                "a queue expiry ends its attempt OVERLOADED or NO_RESPONDERS, not {}",
                code.as_str_name()
            )
        );
    }
}

#[test]
fn a_queue_expiry_never_takes_an_outcome_the_core_does_not_decide() {
    let cases = [
        (
            OutcomeCode::Ok,
            ResolveError::Outcome(DecidedOutcomeError::ResponderOnly { code: "OK" }),
        ),
        (
            OutcomeCode::AppError,
            ResolveError::Outcome(DecidedOutcomeError::ResponderOnly { code: "APP_ERROR" }),
        ),
        (
            OutcomeCode::Unspecified,
            ResolveError::Outcome(DecidedOutcomeError::Unspecified),
        ),
    ];

    for (code, expected) in cases {
        assert_eq!(
            Resolving::new(&of_attempt(queue_expired(code, ""), Next::Final)),
            Err(expected),
            "{code:?}"
        );
    }
}

#[test]
fn a_queue_expiry_applies_to_an_attempt_and_takes_next_final() {
    let reason = || queue_expired(OutcomeCode::Overloaded, "");

    assert_eq!(
        Resolving::new(&of_call(reason(), Next::Final)),
        Err(ResolveError::WrongTarget {
            reason: "QueueExpired",
            expected: "an attempt"
        })
    );
    assert_eq!(
        Resolving::new(&of_attempt(reason(), stop(OutcomeCode::Overloaded, ""))),
        Err(ResolveError::WrongContinuation {
            reason: "QueueExpired",
            expected: "Next::Final or Next::RetryAt"
        })
    );
    assert!(Resolving::new(&of_attempt(reason(), Next::RetryAt(ts(5)))).is_ok());
}

#[test]
fn the_backend_decides_a_collect_itself() {
    let resolve = of_call(ResolveReason::CollectSatisfied, Next::Final);

    assert_eq!(
        Resolving::new(&resolve),
        Err(ResolveError::CollectIsTheBackends)
    );
    assert!(matches!(
        BackendError::from(ResolveError::CollectIsTheBackends),
        BackendError::Invalid { .. }
    ));
}

#[test]
fn a_deadline_applies_to_a_call_and_not_to_one_of_its_branches() {
    let resolve = Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Branch {
            call_id: call_id(),
            branch: Branch::Group("blue".parse().unwrap()),
            attempt: ostrel_gateway_proto::identifiers::AttemptNumber::FIRST,
        },
        next: Next::Final,
    };

    assert_eq!(
        Resolving::new(&resolve),
        Err(ResolveError::WrongTarget {
            reason: "Deadline",
            expected: "a call"
        })
    );
}

#[test]
fn the_failure_of_a_branch_is_sent_with_its_branch_and_its_continuation() {
    let resolve = Resolve {
        reason: ResolveReason::Fail {
            outcome: Outcome {
                code: OutcomeCode::Overloaded.into(),
                ..Outcome::default()
            },
        },
        target: ResolveTarget::Branch {
            call_id: call_id(),
            branch: Branch::Group("blue".parse().unwrap()),
            attempt: ostrel_gateway_proto::identifiers::AttemptNumber::FIRST,
        },
        next: Next::RetryAt(ts(5)),
    };

    let args = Resolving::new(&resolve).unwrap().args();

    let sent = &Resolving::new(&of_call(
        ResolveReason::Fail {
            outcome: Outcome {
                code: OutcomeCode::Overloaded.into(),
                ..Outcome::default()
            },
        },
        Next::RetryAt(ts(5)),
    ))
    .unwrap()
    .args();
    assert_ne!(&args, sent, "the branch is named");
    assert!(
        Resolving::new(&Resolve {
            next: Next::Redeliver {
                span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queue_expires_at: ts(9)
            },
            ..resolve
        })
        .is_err()
    );
}

#[test]
fn a_stream_end_brings_its_outcome_and_the_reason_its_attempts_stop_for() {
    assert_eq!(
        args_of(&of_call(ResolveReason::StreamIdle, Next::Final)),
        expected_args(
            "stream_idle",
            ("", ""),
            ("DEADLINE_EXCEEDED", &details("IDLE_TIMEOUT"), ""),
            "IDLE_TIMEOUT"
        )
    );
    assert_eq!(
        args_of(&of_call(
            ResolveReason::StreamInterrupted { detail_code: None },
            Next::Final
        )),
        expected_args(
            "stream_interrupted",
            ("", ""),
            ("STREAM_INTERRUPTED", &details(""), ""),
            "STREAM_INTERRUPTED"
        )
    );
}

#[test]
fn a_stream_end_takes_a_call_and_no_continuation_but_final() {
    for (reason, name) in [
        (
            ResolveReason::StreamInterrupted { detail_code: None },
            "StreamInterrupted",
        ),
        (ResolveReason::StreamIdle, "StreamIdle"),
    ] {
        assert_eq!(
            Resolving::new(&of_attempt(reason.clone(), Next::Final)).unwrap_err(),
            ResolveError::WrongTarget {
                reason: name,
                expected: "a call"
            }
        );
        assert_eq!(
            Resolving::new(&of_call(reason, Next::RetryAt(ts(9)))).unwrap_err(),
            ResolveError::WrongContinuation {
                reason: name,
                expected: "Next::Final"
            }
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
        expected: "Next::Stop or Next::StopAndRetryAt",
    };
    let ending = |reason| ResolveError::WrongContinuation {
        reason,
        expected: "Next::Final, Next::RetryAt or Next::Redeliver",
    };
    let final_or_retry = |reason| ResolveError::WrongContinuation {
        reason,
        expected: "Next::Final or Next::RetryAt",
    };
    let pending = || stop(OutcomeCode::DeadlineExceeded, "");
    let cases = [
        (
            of_call(ResolveReason::Deadline, pending()),
            final_only("Deadline"),
        ),
        (
            of_call(fail(OutcomeCode::Internal, ""), pending()),
            final_or_retry("Fail"),
        ),
        (
            of_attempt(ResolveReason::AttemptLost, pending()),
            ending("AttemptLost"),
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

fn resolving_a_lost_attempt() -> Resolving {
    Resolving::new(&of_attempt(ResolveReason::AttemptLost, Next::Final)).unwrap()
}

#[test]
fn a_resolution_is_applied_with_what_it_moved_or_stale() {
    let applied = Value::Array(vec![
        text("applied"),
        Value::Array(vec![
            text("new"),
            text(CREATE),
            Value::Int(1),
            Value::Int(MOVED_ADMITTED_AT),
            text("RUNNING"),
            text("COMPLETED"),
            Value::Array(vec![
                text("RESPONDER_LOST"),
                text("UNKNOWN"),
                Value::Int(2),
                text(""),
            ]),
            Value::Array(vec![Value::Array(vec![
                text(""),
                Value::Int(2),
                text(CREATE),
                text(MOVED_GROUP),
                text("RUNNING"),
                text("ENDED"),
                Value::Array(vec![
                    text("RESPONDER_LOST"),
                    text("UNKNOWN"),
                    Value::Int(0),
                    text(""),
                ]),
            ])]),
            Value::Array(vec![text("nothing")]),
            Value::Int(0),
            text(""),
        ]),
    ]);

    assert_eq!(
        resolving_a_lost_attempt().transition(applied).unwrap(),
        Transition::Applied(Moved {
            made: Made::New,
            call: CallMove {
                sampled: false,
                trace_id: None,
                led_to: LedTo::Nothing,
                op: create(),
                exchange_pattern: ExchangePattern::RequestResponse,
                admitted_at: ts(MOVED_ADMITTED_AT),
                left: CallState::Running,
                entered: CallState::Completed,
                outcome: Some(Outcome {
                    code: OutcomeCode::ResponderLost.into(),
                    executed: Executed::Unknown.into(),
                    attempts: 2,
                    call_id: CALL.to_owned(),
                    ..Outcome::default()
                }),
            },
            attempts: vec![AttemptMove {
                op: create(),
                group: moved_group(),
                attempt: attempt(),
                left: AttemptPhase::Running,
                entered: AttemptPhase::Ended,
                outcome: Some(Outcome {
                    code: OutcomeCode::ResponderLost.into(),
                    executed: Executed::Unknown.into(),
                    ..Outcome::default()
                }),
            }],
        })
    );
    assert_eq!(
        resolving_a_lost_attempt()
            .transition(Value::Array(vec![text("stale")]))
            .unwrap(),
        Transition::Stale
    );
}

#[test]
fn an_unknown_resolve_outcome_is_unexpected() {
    let error = resolving_a_lost_attempt()
        .transition(Value::Array(vec![text("stopped")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "resolve",
            expected: "a known reply tag",
            found: "\"stopped\"".to_owned(),
        }
    );
}

#[test]
fn a_wait_expiry_of_a_call_brings_no_responders_and_stops_nothing() {
    assert_eq!(
        args_of(&of_call(ResolveReason::WaitExpired, Next::Final)),
        expected_args("wait_expired", ("", ""), ("NO_RESPONDERS", &[], ""), "")
    );
}

#[test]
fn a_wait_expiry_applies_to_a_call_and_takes_next_final() {
    assert_eq!(
        Resolving::new(&of_attempt(ResolveReason::WaitExpired, Next::Final)),
        Err(ResolveError::WrongTarget {
            reason: "WaitExpired",
            expected: "a call"
        })
    );
    assert_eq!(
        Resolving::new(&of_call(
            ResolveReason::WaitExpired,
            stop(OutcomeCode::NoResponders, "")
        )),
        Err(ResolveError::WrongContinuation {
            reason: "WaitExpired",
            expected: "Next::Final or Next::RetryAt"
        })
    );
}

#[test]
fn a_stream_interruption_sends_its_detail_code_in_the_outcome_and_still_stops_for_its_code() {
    assert_eq!(
        args_of(&of_call(
            ResolveReason::StreamInterrupted {
                detail_code: Some("SEQ_GAP".to_owned())
            },
            Next::Final
        )),
        expected_args(
            "stream_interrupted",
            ("", ""),
            ("STREAM_INTERRUPTED", &details("SEQ_GAP"), ""),
            "STREAM_INTERRUPTED"
        )
    );
}

#[test]
fn a_stream_interruption_with_an_empty_detail_code_is_refused() {
    assert_eq!(
        Resolving::new(&of_call(
            ResolveReason::StreamInterrupted {
                detail_code: Some(String::new())
            },
            Next::Final
        ))
        .unwrap_err(),
        ResolveError::EmptyDetailCode
    );
}
