use ostrel_backend::BackendError;
use ostrel_gateway_proto::identifiers::CallId;
use redis::Value;

use super::*;
use crate::error::RedisBackendError;
use crate::scripts::ScriptName;

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn reply(script: ScriptName, fields: &[Value]) -> Fields {
    Fields::new(script, Value::Array(fields.to_vec())).unwrap()
}

fn unexpected(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("a reply that does not parse is an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn a_tag_the_closing_script_does_not_send_is_an_unexpected_reply() {
    let refused = ops_closing(reply(ScriptName::CloseOps, &[text("shut")])).unwrap_err();

    assert_eq!(
        unexpected(&refused),
        &RedisBackendError::UnexpectedReply {
            script: "close_ops",
            expected: "a known reply tag",
            found: "\"shut\"".to_owned(),
        }
    );
}

#[test]
fn a_tag_the_check_of_the_closure_does_not_send_is_an_unexpected_reply() {
    let refused = ops_closed(reply(ScriptName::OpsClosedFor, &[text("ajar")])).unwrap_err();

    assert_eq!(
        unexpected(&refused),
        &RedisBackendError::UnexpectedReply {
            script: "ops_closed_for",
            expected: "a known reply tag",
            found: "\"ajar\"".to_owned(),
        }
    );
}

#[test]
fn a_tag_the_reclaim_does_not_send_is_an_unexpected_reply() {
    let refused = contract_stands(reply(ScriptName::ReclaimOps, &[text("maybe")])).unwrap_err();

    assert_eq!(
        unexpected(&refused),
        &RedisBackendError::UnexpectedReply {
            script: "reclaim_ops",
            expected: "a known reply tag",
            found: "\"maybe\"".to_owned(),
        }
    );
}

#[test]
fn a_tag_the_look_does_not_send_is_an_unexpected_reply() {
    let refused = live_call_look(reply(ScriptName::LookForLiveCall, &[text("some")])).unwrap_err();

    assert_eq!(
        unexpected(&refused),
        &RedisBackendError::UnexpectedReply {
            script: "look_for_live_call",
            expected: "a known reply tag",
            found: "\"some\"".to_owned(),
        }
    );
}

#[test]
fn a_look_that_names_no_call_to_go_on_after_is_an_unexpected_reply_and_not_a_bad_request() {
    let refused = live_call_look(reply(
        ScriptName::LookForLiveCall,
        &[text("more"), text("not-a-call")],
    ))
    .unwrap_err();

    assert_eq!(
        unexpected(&refused),
        &RedisBackendError::UnexpectedReply {
            script: "look_for_live_call",
            expected: "a call id",
            found: "\"not-a-call\"".to_owned(),
        }
    );
}

#[test]
fn a_look_that_goes_on_names_the_call_to_go_on_after() {
    let last = CallId::generate();

    let look = live_call_look(reply(
        ScriptName::LookForLiveCall,
        &[text("more"), text(&last.to_string())],
    ))
    .unwrap();

    assert_eq!(look, LiveCallLook::More { after: last });
}

#[test]
fn a_lease_the_shard_cannot_hold_is_invalid_as_a_setting_of_the_node() {
    let refused = ops_closing(reply(ScriptName::CloseOps, &[text("lease_unusable")])).unwrap_err();

    assert!(
        matches!(refused, BackendError::Invalid { .. }),
        "{refused:?}"
    );
}
