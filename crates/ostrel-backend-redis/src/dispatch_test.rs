use std::num::NonZeroU32;

use ostrel_backend::types::{CallMove, CallState, CollectRule, LedTo, Made, Moved, SessionId};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch};

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{CREATE, MOVED_ADMITTED_AT, create, ts};
use crate::ttl::MAX_EXACT_INTEGER;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn to_default() -> DispatchSpec {
    DispatchSpec {
        prefer: None,
        target: Target::Group {
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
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
            .text("one")
            .text("")
            .text("0000000000000001")
            .text("")
            .text(0)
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
            .text("one")
            .text("")
            .text("0000000000000001")
            .text("")
            .text(0)
    );
}

#[test]
fn a_broadcast_is_sent_with_its_collect_policy_and_its_groups_in_order() {
    let broadcast = |collect| DispatchSpec {
        target: Target::Broadcast {
            branches: branches_of(vec!["blue".parse().unwrap(), "green".parse().unwrap()]),
        },
        collect: Some(collect),
        ..to_default()
    };
    let sent = |collect| {
        Dispatching::new(call_id(), &broadcast(collect))
            .unwrap()
            .args()
    };
    let expected = |collect: &str| {
        ScriptArgs::new()
            .text(CALL)
            .text("")
            .text("*")
            .text(2)
            .text(9_000)
            .text("")
            .text("")
            .text("broadcast")
            .text(collect)
            .text(2)
            .text("blue")
            .text("green")
            .text("0000000000000001")
            .text("0000000000000001")
    };

    assert_eq!(sent(CollectRule::All), expected(r#"{"kind":"ALL"}"#));
    assert_eq!(
        sent(CollectRule::FirstOk),
        expected(r#"{"kind":"FIRST_OK"}"#)
    );
    assert_eq!(
        sent(CollectRule::Quorum(NonZeroU32::new(2).unwrap())),
        expected(r#"{"kind":"QUORUM","n":2}"#)
    );
}

#[test]
fn the_retry_of_a_branch_names_the_branch_and_its_group() {
    let branch = Branch::Group("blue".parse().unwrap());
    let retry = DispatchSpec {
        target: Target::Group {
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: branch.clone(),
            group: "blue".parse().unwrap(),
        },
        ..to_default()
    };

    assert_eq!(
        Dispatching::new(call_id(), &retry).map(|dispatching| dispatching.args()),
        Ok(ScriptArgs::new()
            .text(CALL)
            .text(branch)
            .text("blue")
            .text(2)
            .text(9_000)
            .text("")
            .text("")
            .text("branch")
            .text("")
            .text("0000000000000001"))
    );
}

#[test]
fn a_dispatch_no_call_can_take_is_rejected_before_the_call_is_looked_up() {
    let group = |name: &str| -> GroupName { name.parse().unwrap() };
    let broadcast = |groups: Vec<GroupName>, collect| DispatchSpec {
        target: Target::Broadcast {
            branches: branches_of(groups),
        },
        collect,
        ..to_default()
    };

    assert_eq!(
        rejection(&broadcast(vec![group("blue")], None)),
        DispatchError::NoCollect { call_id: call_id() }
    );
    assert_eq!(
        rejection(&broadcast(Vec::new(), Some(CollectRule::All))),
        DispatchError::NoGroups { call_id: call_id() }
    );
    assert_eq!(
        rejection(&broadcast(
            vec![group("blue"), group("green"), group("blue")],
            Some(CollectRule::All)
        )),
        DispatchError::RepeatedGroup {
            call_id: call_id(),
            group: group("blue"),
        }
    );
    assert_eq!(
        rejection(&broadcast(
            vec![group("blue"), group("green")],
            Some(CollectRule::Quorum(NonZeroU32::new(3).unwrap()))
        )),
        DispatchError::QuorumAboveBranches {
            call_id: call_id(),
            quorum: 3,
            branches: 2,
        }
    );
    assert_eq!(
        rejection(&DispatchSpec {
            target: Target::Group {
                span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                branch: Branch::Group(group("blue")),
                group: group("green"),
            },
            ..to_default()
        }),
        DispatchError::BranchOfOtherGroup {
            call_id: call_id(),
            branch: Branch::Group(group("blue")),
            group: group("green"),
        }
    );
    assert_eq!(
        rejection(&DispatchSpec {
            collect: Some(CollectRule::FirstOk),
            ..to_default()
        }),
        DispatchError::Collect { call_id: call_id() }
    );
}

#[test]
fn a_dispatch_to_the_unassigned_queue_names_the_star_group_and_no_groups_that_may_claim() {
    let unassigned = DispatchSpec {
        target: Target::Unassigned {
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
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
            .text("")
            .text("one")
            .text("")
            .text("0000000000000001")
            .text("")
            .text(0))
    );
}

#[test]
fn the_groups_that_may_claim_from_the_unassigned_queue_are_sent_as_a_list_even_when_there_are_none()
{
    let allowing = |groups: Vec<GroupName>| DispatchSpec {
        target: Target::Unassigned {
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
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
            .text("one")
            .text("")
            .text("0000000000000001")
            .text("")
            .text(0)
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
            .text("")
            .text("one")
            .text("")
            .text("0000000000000001")
            .text("")
            .text(0))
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
            DispatchError::Collect { call_id: call_id() },
            format!(
                "a Collect Policy goes with a Broadcast target only: call {CALL} is dispatched to one group"
            ),
        ),
        (
            DispatchError::NoCollect { call_id: call_id() },
            format!("a Broadcast of call {CALL} needs a Collect Policy"),
        ),
        (
            DispatchError::NoGroups { call_id: call_id() },
            format!("a Broadcast of call {CALL} has no group"),
        ),
        (
            DispatchError::RepeatedGroup {
                call_id: call_id(),
                group: "blue".parse().unwrap(),
            },
            format!("a Broadcast of call {CALL} names group blue twice"),
        ),
        (
            DispatchError::QuorumAboveBranches {
                call_id: call_id(),
                quorum: 3,
                branches: 2,
            },
            format!("a quorum of 3 cannot be reached by the 2 branches of call {CALL}"),
        ),
        (
            DispatchError::BranchOfOtherGroup {
                call_id: call_id(),
                branch: Branch::Group("blue".parse().unwrap()),
                group: "green".parse().unwrap(),
            },
            format!("branch blue of call {CALL} is retried in group green, not its own"),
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
                    text(CREATE),
                    Value::Int(1),
                    Value::Int(MOVED_ADMITTED_AT),
                    text("ADMITTED"),
                    text("QUEUED"),
                    Value::Array(Vec::new()),
                    Value::Array(Vec::new()),
                    Value::Array(vec![text("nothing")]),
                    Value::Int(0),
                    text(""),
                ]),
            ]))
            .unwrap(),
        Transition::Applied(Moved {
            made: Made::New,
            call: CallMove {
                sampled: false,
                trace_id: None,
                led_to: LedTo::Nothing,
                op: create(),
                exchange_pattern: ExchangePattern::RequestResponse,
                admitted_at: ts(MOVED_ADMITTED_AT),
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
fn a_dispatch_the_script_finds_invalid_for_its_call_says_why() {
    let dispatching = Dispatching::new(call_id(), &to_default()).unwrap();

    let error = dispatching
        .transition(Value::Array(vec![
            text("invalid"),
            text("call c is a Broadcast"),
        ]))
        .unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "call c is a Broadcast"),
        "{error:?}"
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
            found: "\"waiting\"".to_owned(),
        }
    );
}

fn branches_of(groups: Vec<GroupName>) -> Vec<BranchTarget> {
    groups
        .into_iter()
        .map(|group| BranchTarget {
            group,
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
        })
        .collect()
}
