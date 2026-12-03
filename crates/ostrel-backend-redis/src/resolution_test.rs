use ostrel_backend::types::ResolveReason;
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch};

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::ts;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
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

fn deadline(target: ResolveTarget, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target,
        next,
    }
}

const NOT_IMPLEMENTED: RedisBackendError = RedisBackendError::NotImplemented { method: "resolve" };

#[test]
fn the_final_deadline_of_a_call_is_applied_to_that_call() {
    let resolving = DeadlineOfCall::new(&deadline(ResolveTarget::Call(call_id()), Next::Final));

    assert_eq!(resolving.unwrap().args(), ScriptArgs::new().text(CALL));
}

#[test]
fn every_other_resolution_is_not_implemented_yet() {
    let attempt = AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    let others = [
        Resolve {
            reason: ResolveReason::QueueExpired,
            target: ResolveTarget::Call(call_id()),
            next: Next::Final,
        },
        deadline(ResolveTarget::Attempt(attempt), Next::Final),
        deadline(
            ResolveTarget::Branch {
                call_id: call_id(),
                branch: Branch::Unicast,
            },
            Next::Final,
        ),
        deadline(ResolveTarget::Call(call_id()), Next::RetryAt(ts(5))),
    ];

    for resolve in others {
        let error = DeadlineOfCall::new(&resolve).unwrap_err();

        assert_eq!(internal(&error), &NOT_IMPLEMENTED, "{resolve:?}");
    }
}

#[test]
fn a_deadline_is_applied_or_stale() {
    let resolving =
        DeadlineOfCall::new(&deadline(ResolveTarget::Call(call_id()), Next::Final)).unwrap();

    assert_eq!(
        resolving
            .transition(Value::Array(vec![text("applied")]))
            .unwrap(),
        Transition::Applied
    );
    assert_eq!(
        resolving
            .transition(Value::Array(vec![text("stale")]))
            .unwrap(),
        Transition::Stale
    );
}

#[test]
fn the_deadline_of_a_call_with_a_claimed_attempt_is_not_implemented_yet() {
    let resolving =
        DeadlineOfCall::new(&deadline(ResolveTarget::Call(call_id()), Next::Final)).unwrap();

    let error = resolving
        .transition(Value::Array(vec![text("attempt_running")]))
        .unwrap_err();

    assert_eq!(internal(&error), &NOT_IMPLEMENTED);
}

#[test]
fn an_unknown_resolve_outcome_is_unexpected() {
    let resolving =
        DeadlineOfCall::new(&deadline(ResolveTarget::Call(call_id()), Next::Final)).unwrap();

    let error = resolving
        .transition(Value::Array(vec![text("stopped")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "resolve",
            expected: "a known reply tag",
            found: "bulk-string('\"stopped\"')".to_owned(),
        }
    );
}
