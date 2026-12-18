use ostrel_backend::types::{CallState, StatusPolicy, UnicastStatus};
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::*;
use crate::error::RedisBackendError;

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn id() -> CallId {
    CallId::generate()
}

fn nothing() -> Value {
    Value::Array(Vec::new())
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn status_reply(dispatch: &str, unicast: Value, attempts: i64) -> Value {
    Value::Array(vec![
        text("status"),
        text("acme.orders.v1.Orders/Create"),
        text("tenant-a"),
        Value::Int(60_000),
        Value::Int(1),
        text(dispatch),
        text("RUNNING"),
        Value::Int(9_000),
        Value::Int(1),
        nothing(),
        nothing(),
        unicast,
        Value::Int(attempts),
        nothing(),
    ])
}

#[test]
fn an_absent_call_has_no_status() {
    let reply = Value::Array(vec![text("absent")]);

    assert_eq!(stored_status(&id(), reply).unwrap(), None);
}

#[test]
fn a_unicast_status_is_read_with_its_pending_outcome_row() {
    let pending = Value::Array(vec![Value::Array(vec![
        text("CANCELLED"),
        text("NO"),
        Value::Int(1),
        text(""),
    ])]);

    let status = stored_status(&id(), status_reply("", pending, 1))
        .unwrap()
        .unwrap();

    assert_eq!(
        (
            status.op_id.as_str(),
            status.tenant.as_str(),
            status.policy,
            status.state,
            status.cancel_requested,
            status.attempts,
            status
                .unicast
                .and_then(|unicast| unicast.pending_outcome)
                .map(|outcome| outcome.code()),
        ),
        (
            "acme.orders.v1.Orders/Create",
            "tenant-a",
            Some(StatusPolicy {
                dispatch: Dispatch::Unicast.into(),
                timeout_ms: 60_000,
                encrypt_payloads: true,
            }),
            CallState::Running,
            true,
            1,
            Some(OutcomeCode::Cancelled),
        )
    );
}

#[test]
fn a_unicast_branch_with_nothing_pending_is_not_a_missing_branch() {
    let none_pending = Value::Array(vec![nothing()]);

    let status = stored_status(&id(), status_reply("", none_pending, 0))
        .unwrap()
        .unwrap();

    assert_eq!(
        status.unicast,
        Some(UnicastStatus {
            pending_outcome: None
        })
    );
}

#[test]
fn a_broadcast_status_has_no_unicast_branch() {
    let status = stored_status(&id(), status_reply("BROADCAST", nothing(), 2))
        .unwrap()
        .unwrap();

    assert_eq!(
        (status.policy.map(|policy| policy.dispatch), status.unicast),
        (Some(Dispatch::Broadcast.into()), None)
    );
}

#[test]
fn a_dispatch_the_script_does_not_name_is_refused() {
    let error = stored_status(&id(), status_reply("EVERYWHERE", nothing(), 0)).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "call_status",
            expected: "a dispatch",
            found: "\"EVERYWHERE\"".to_owned(),
        }
    );
}

#[test]
fn a_tag_the_script_does_not_send_is_refused() {
    let error = stored_status(&id(), Value::Array(vec![text("call")])).unwrap_err();

    assert!(matches!(
        internal(&error),
        RedisBackendError::UnexpectedReply {
            script: "call_status",
            ..
        }
    ));
}
