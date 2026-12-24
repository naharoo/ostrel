use ostrel_backend::types::{ResolveReason, ResolveTarget};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use super::*;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn attempt(number: u32) -> AttemptRef {
    AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(number).unwrap(),
    }
}

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn decided(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

fn stop(code: OutcomeCode) -> Next {
    Next::Stop {
        pending_outcome: decided(code),
    }
}

fn of_attempt(reason: ResolveReason, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt(2)),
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

fn refused(resolve: &Resolve) -> String {
    match Resolving::new(resolve) {
        Err(error) => BackendError::from(error).to_string(),
        Ok(resolving) => panic!("expected a refusal, got {resolving:?}"),
    }
}

fn params(resolve: &Resolve) -> Params {
    Resolving::new(resolve).unwrap().params()
}

#[test]
fn a_deadline_resolution_names_the_call_the_code_deadline_exceeded_and_stops_attempts_for_the_deadline()
 {
    let params = params(&of_call(ResolveReason::Deadline, Next::Final));

    assert_eq!(params.kind, "deadline");
    assert_eq!(params.call_id, CALL);
    assert_eq!(params.branch, "");
    assert_eq!(params.attempt, None);
    assert_eq!(params.code, Some("DEADLINE_EXCEEDED"));
    assert_eq!(params.reason, Some("DEADLINE"));
    assert_eq!(params.upon, "final");
}

#[test]
fn a_lost_attempt_names_its_attempt_and_says_it_may_have_executed() {
    let params = params(&of_attempt(
        ResolveReason::AttemptLost,
        Next::RetryAt(ts(900)),
    ));

    assert_eq!(params.kind, "attempt_lost");
    assert_eq!(params.attempt, Some(2));
    assert_eq!(params.code, Some("RESPONDER_LOST"));
    assert_eq!(params.attempt_executed, Some("UNKNOWN"));
    assert_eq!(params.upon, "retry");
    assert_eq!(params.at, Some(900));
}

#[test]
fn a_timeout_that_stops_the_attempt_carries_the_pending_outcome_or_the_retry() {
    let pending = params(&of_attempt(
        ResolveReason::AttemptTimedOut,
        stop(OutcomeCode::DeadlineExceeded),
    ));
    let retrying = params(&of_attempt(
        ResolveReason::ProgressMissed,
        Next::StopAndRetryAt(ts(77)),
    ));

    assert_eq!(pending.kind, "attempt_timed_out");
    assert_eq!(pending.code, Some("DEADLINE_EXCEEDED"));
    assert_eq!(pending.reason, Some("ATTEMPT_TIMEOUT"));
    assert_eq!(pending.upon, "stop");
    assert_eq!(retrying.kind, "progress_missed");
    assert_eq!(retrying.code, None);
    assert_eq!(retrying.reason, Some("PROGRESS_TIMEOUT"));
    assert_eq!((retrying.upon, retrying.at), ("stop_retry", Some(77)));
}

#[test]
fn a_reselection_names_the_group_and_the_new_queue_expiry() {
    let group = "eu".parse().unwrap();
    let params = params(&of_attempt(
        ResolveReason::QueueReselected {
            group,
            queue_expires_at: ts(4_000),
        },
        Next::Final,
    ));

    assert_eq!(params.kind, "reselect");
    assert_eq!(params.group.as_deref(), Some("eu"));
    assert_eq!(params.queue_expires_at, Some(4_000));
}

#[test]
fn a_failure_of_a_branch_names_the_branch_and_its_attempt_number() {
    let resolve = Resolve {
        reason: ResolveReason::Fail {
            outcome: decided(OutcomeCode::Unavailable),
        },
        target: ResolveTarget::Branch {
            call_id: call_id(),
            branch: Branch::Group("eu".parse().unwrap()),
            attempt: AttemptNumber::try_from(3).unwrap(),
        },
        next: Next::RetryAt(ts(5)),
    };

    let params = params(&resolve);

    assert_eq!(params.kind, "fail_branch");
    assert_eq!(params.branch, "eu");
    assert_eq!(params.attempt, Some(3));
    assert_eq!(params.reason, Some("UNAVAILABLE"));
}

#[test]
fn a_stream_end_names_its_kind_and_the_reason_it_stops_attempts_for() {
    let params = params(&of_call(ResolveReason::StreamIdle, Next::Final));

    assert_eq!(params.kind, "stream_idle");
    assert_eq!(params.code, Some("DEADLINE_EXCEEDED"));
    assert_eq!(params.reason, Some("IDLE_TIMEOUT"));
}

#[test]
fn the_collect_policy_is_decided_by_the_backend_and_no_resolution_names_it() {
    assert!(
        refused(&of_call(ResolveReason::CollectSatisfied, Next::Final)).contains("Collect Policy")
    );
}

#[test]
fn a_reason_is_refused_for_a_target_it_does_not_apply_to() {
    assert!(refused(&of_attempt(ResolveReason::Deadline, Next::Final)).contains("a call"));
    assert!(refused(&of_call(ResolveReason::AttemptLost, Next::Final)).contains("an attempt"));
}

#[test]
fn a_reason_is_refused_a_continuation_it_does_not_take() {
    assert!(
        refused(&of_call(ResolveReason::Deadline, Next::RetryAt(ts(1)))).contains("Next::Final")
    );
    assert!(
        refused(&of_attempt(ResolveReason::AttemptTimedOut, Next::Final)).contains("Next::Stop")
    );
    assert!(
        refused(&of_attempt(
            ResolveReason::AttemptLost,
            stop(OutcomeCode::Cancelled)
        ))
        .contains("Next::Redeliver")
    );
}

#[test]
fn an_outcome_the_core_decides_cannot_be_ok_and_a_queue_expiry_ends_overloaded_or_without_responders()
 {
    let fail = |code| {
        of_attempt(
            ResolveReason::Fail {
                outcome: decided(code),
            },
            Next::Final,
        )
    };
    let expired = |code| {
        of_attempt(
            ResolveReason::QueueExpired {
                outcome: decided(code),
            },
            Next::Final,
        )
    };

    assert!(refused(&fail(OutcomeCode::Ok)).contains("OK"));
    assert!(refused(&expired(OutcomeCode::Cancelled)).contains("OVERLOADED"));
    assert!(Resolving::new(&expired(OutcomeCode::NoResponders)).is_ok());
}

#[test]
fn a_reselection_of_a_branch_is_refused() {
    let resolve = Resolve {
        reason: ResolveReason::QueueReselected {
            group: "eu".parse().unwrap(),
            queue_expires_at: ts(1),
        },
        target: ResolveTarget::Attempt(AttemptRef {
            call_id: call_id(),
            branch: Branch::Group("eu".parse().unwrap()),
            attempt: AttemptNumber::try_from(1).unwrap(),
        }),
        next: Next::Final,
    };

    assert!(refused(&resolve).contains("reselection"));
}

#[test]
fn a_stream_interrupted_with_an_empty_detail_code_is_refused_and_a_missing_one_is_not() {
    let interrupted = |detail_code| {
        of_call(
            ResolveReason::StreamInterrupted { detail_code },
            Next::Final,
        )
    };

    assert!(refused(&interrupted(Some(String::new()))).contains("detail code"));
    assert!(Resolving::new(&interrupted(None)).is_ok());
}

#[test]
fn a_violated_stream_ends_rejected_or_failed_and_no_other_way() {
    let violated = |code| {
        of_call(
            ResolveReason::StreamViolated {
                outcome: decided(code),
            },
            Next::Final,
        )
    };

    assert!(Resolving::new(&violated(OutcomeCode::Rejected)).is_ok());
    assert!(Resolving::new(&violated(OutcomeCode::ResponderFailed)).is_ok());
    assert!(refused(&violated(OutcomeCode::Cancelled)).contains("REJECTED"));
}

#[test]
fn a_continuation_beyond_the_time_range_is_refused() {
    let beyond = ts(ostrel_backend::types::MAX_BACKEND_TIME_MICROS + 1);

    assert!(
        refused(&of_attempt(
            ResolveReason::AttemptLost,
            Next::RetryAt(beyond)
        ))
        .contains("time range")
    );
}
