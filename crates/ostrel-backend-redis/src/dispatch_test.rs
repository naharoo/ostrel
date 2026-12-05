use ostrel_backend::types::{CallMove, CallState, CollectRule, Made, Moved, SessionId};
use ostrel_proto::identifiers::{AttemptNumber, Branch};

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::ts;
use crate::ttl::MAX_EXACT_INTEGER;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn to_default() -> DispatchSpec {
    DispatchSpec {
        target: Target::Group {
            branch: Branch::Unicast,
            group: "default".parse().unwrap(),
        },
        attempt: AttemptNumber::try_from(2).unwrap(),
        queue_expires_at: ts(9_000),
        avoid_session: None,
        collect: None,
    }
}

fn rejection(spec: &DispatchSpec) -> DispatchError {
    match Dispatching::new(call_id(), spec) {
        Ok(dispatching) => panic!("expected a rejection, got {dispatching:?}"),
        Err(error) => error,
    }
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn dispatch_sends_the_call_its_branch_group_attempt_and_queue_expiry() {
    let args = Dispatching::new(call_id(), &to_default()).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(CALL)
            .text("")
            .text("default")
            .text(2)
            .text(9_000)
            .text("")
            .text("")
    );
}

#[test]
fn the_session_to_avoid_is_sent_with_the_dispatch() {
    let avoiding = DispatchSpec {
        avoid_session: Some(SessionId::try_from("s0").unwrap()),
        ..to_default()
    };

    assert_eq!(
        Dispatching::new(call_id(), &avoiding).unwrap().args(),
        ScriptArgs::new()
            .text(CALL)
            .text("")
            .text("default")
            .text(2)
            .text(9_000)
            .text("s0")
            .text("")
    );
}

#[test]
fn a_target_a_unicast_call_cannot_take_is_rejected() {
    let broadcast = DispatchSpec {
        target: Target::Broadcast {
            groups: vec!["default".parse().unwrap()],
        },
        ..to_default()
    };
    assert_eq!(
        rejection(&broadcast),
        DispatchError::BroadcastTarget { call_id: call_id() }
    );

    let branch = Branch::Group("default".parse().unwrap());
    let broadcast_branch = DispatchSpec {
        target: Target::Group {
            branch: branch.clone(),
            group: "default".parse().unwrap(),
        },
        ..to_default()
    };
    assert_eq!(
        rejection(&broadcast_branch),
        DispatchError::BroadcastBranch {
            call_id: call_id(),
            branch,
        }
    );

    let collect = DispatchSpec {
        collect: Some(CollectRule::FirstOk),
        ..to_default()
    };
    assert_eq!(
        rejection(&collect),
        DispatchError::Collect { call_id: call_id() }
    );
}

#[test]
fn a_dispatch_to_the_unassigned_queue_names_the_star_group_and_no_groups_that_may_claim() {
    let unassigned = DispatchSpec {
        target: Target::Unassigned {
            allowed_groups: None,
        },
        ..to_default()
    };

    assert_eq!(
        Dispatching::new(call_id(), &unassigned).map(|dispatching| dispatching.args()),
        Ok(ScriptArgs::new()
            .text(CALL)
            .text("")
            .text("*")
            .text(2)
            .text(9_000)
            .text("")
            .text(""))
    );
}

#[test]
fn the_groups_that_may_claim_from_the_unassigned_queue_are_sent_as_a_list_even_when_there_are_none()
{
    let allowing = |groups: Vec<GroupName>| DispatchSpec {
        target: Target::Unassigned {
            allowed_groups: Some(groups),
        },
        ..to_default()
    };
    let sent = |spec: &DispatchSpec| Dispatching::new(call_id(), spec).unwrap().args();
    let expected = |groups: &str| {
        ScriptArgs::new()
            .text(CALL)
            .text("")
            .text("*")
            .text(2)
            .text(9_000)
            .text("")
            .text(groups)
    };

    assert_eq!(
        sent(&allowing(vec![
            "blue".parse().unwrap(),
            "green".parse().unwrap()
        ])),
        expected(r#"["blue","green"]"#)
    );
    assert_eq!(sent(&allowing(Vec::new())), expected("[]"));
}

#[test]
fn a_queue_expiry_beyond_the_backend_time_range_is_rejected() {
    let at_limit = DispatchSpec {
        queue_expires_at: ts(MAX_EXACT_INTEGER),
        ..to_default()
    };
    assert_eq!(
        Dispatching::new(call_id(), &at_limit).map(|dispatching| dispatching.args()),
        Ok(ScriptArgs::new()
            .text(call_id())
            .text(Branch::Unicast)
            .text("default")
            .text(2)
            .text(at_limit.queue_expires_at)
            .text("")
            .text(""))
    );

    let beyond = DispatchSpec {
        queue_expires_at: ts(MAX_EXACT_INTEGER + 1),
        ..to_default()
    };
    assert_eq!(
        rejection(&beyond),
        DispatchError::QueueExpiryBeyondRange {
            call_id: call_id(),
            queue_expires_at: beyond.queue_expires_at,
        }
    );
}

#[test]
fn a_rejected_dispatch_is_an_invalid_request_saying_why() {
    let cases = [
        (
            DispatchError::BroadcastTarget { call_id: call_id() },
            format!("call {CALL} is unicast: it has no Broadcast target"),
        ),
        (
            DispatchError::BroadcastBranch {
                call_id: call_id(),
                branch: Branch::Group("blue".parse().unwrap()),
            },
            format!("call {CALL} is unicast: it has no branch blue"),
        ),
        (
            DispatchError::Collect { call_id: call_id() },
            format!("call {CALL} is unicast: it takes no Collect Policy"),
        ),
        (
            DispatchError::QueueExpiryBeyondRange {
                call_id: call_id(),
                queue_expires_at: ts(MAX_EXACT_INTEGER + 1),
            },
            format!(
                "the queue expiry 9007199254740993 of call {CALL} is beyond the backend time range"
            ),
        ),
    ];

    for (error, detail) in cases {
        let rejected = BackendError::from(error);
        let BackendError::Invalid { detail: found } = &rejected else {
            panic!("expected an invalid request, got {rejected:?}");
        };
        assert_eq!(found, &detail);
    }
}

#[test]
fn a_dispatch_is_applied_or_stale() {
    let dispatching = Dispatching::new(call_id(), &to_default()).unwrap();

    assert_eq!(
        dispatching
            .transition(Value::Array(vec![
                text("applied"),
                Value::Array(vec![
                    text("new"),
                    text("ADMITTED"),
                    text("QUEUED"),
                    Value::Array(Vec::new()),
                    Value::Array(Vec::new()),
                ]),
            ]))
            .unwrap(),
        Transition::Applied(Moved {
            made: Made::New,
            call: CallMove {
                left: CallState::Admitted,
                entered: CallState::Queued,
                outcome: None,
            },
            attempts: Vec::new(),
        })
    );
    assert_eq!(
        dispatching
            .transition(Value::Array(vec![text("stale")]))
            .unwrap(),
        Transition::Stale
    );
}

#[test]
fn an_unknown_dispatch_outcome_is_unexpected() {
    let dispatching = Dispatching::new(call_id(), &to_default()).unwrap();

    let error = dispatching
        .transition(Value::Array(vec![text("waiting")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "dispatch",
            expected: "a known reply tag",
            found: "bulk-string('\"waiting\"')".to_owned(),
        }
    );
}
