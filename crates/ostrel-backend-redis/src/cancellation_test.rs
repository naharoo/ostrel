use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::error::{RedisBackendError, UnsupportedFeature};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn request(reason: &str) -> CancelRequest {
    CancelRequest {
        reason: reason.to_owned(),
        by: "client-a".to_owned(),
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

fn result_of(reply: Value) -> Result<CancelResult> {
    let request = request("caller gave up");
    Cancelling::new(&CallSelector::CallId(call_id()), &request)?.result(reply)
}

#[test]
fn a_cancel_is_sent_with_its_call_reason_requester_and_the_outcome_it_brings() {
    let request = request("caller gave up");

    let cancelling = Cancelling::new(&CallSelector::CallId(call_id()), &request).unwrap();

    assert_eq!(
        cancelling.args(),
        ScriptArgs::new()
            .text(CALL)
            .text("caller gave up")
            .text("client-a")
            .text("CANCELLED")
    );
}

#[test]
fn a_reason_of_256_characters_is_accepted_and_one_more_is_refused() {
    let longest = request(&"é".repeat(256));
    let too_long = request(&"é".repeat(257));
    let selector = CallSelector::CallId(call_id());

    assert_eq!(
        Cancelling::new(&selector, &longest).map(|cancelling| cancelling.args()),
        Ok(ScriptArgs::new()
            .text(CALL)
            .text("é".repeat(256))
            .text("client-a")
            .text("CANCELLED"))
    );
    assert_eq!(
        Cancelling::new(&selector, &too_long).unwrap_err(),
        CancelError::Reason(CancelReasonError::TooLong { characters: 257 })
    );
}

#[test]
fn a_reason_too_long_is_an_invalid_request_saying_why() {
    let BackendError::Invalid { detail } =
        BackendError::from(CancelError::Reason(CancelReasonError::TooLong {
            characters: 257,
        }))
    else {
        panic!("expected an invalid request");
    };

    assert_eq!(detail, "a cancel reason has 257 characters, more than 256");
}

#[test]
fn selecting_a_call_by_idempotency_key_needs_deduplication() {
    let request = request("caller gave up");
    let selector = CallSelector::IdempotencyKey {
        op: "acme.orders.v1.Orders/Create".parse().unwrap(),
        scope: "tenant-a".to_owned(),
        key: "key-1".to_owned(),
    };

    let error = Cancelling::new(&selector, &request).unwrap_err();

    assert_eq!(
        error,
        CancelError::Unsupported {
            feature: UnsupportedFeature::Dedup
        }
    );
    assert_eq!(
        internal(&BackendError::from(error)),
        &RedisBackendError::Unsupported {
            feature: UnsupportedFeature::Dedup
        }
    );
}

#[test]
fn an_unknown_call_is_not_found() {
    assert_eq!(
        result_of(Value::Array(vec![text("not_found")])).unwrap(),
        CancelResult::NotFound
    );
}

#[test]
fn a_running_call_is_stopping() {
    assert_eq!(
        result_of(Value::Array(vec![text("stopping")])).unwrap(),
        CancelResult::Stopping { call_id: call_id() }
    );
}

#[test]
fn a_finished_call_returns_its_outcome_naming_the_call() {
    let reply = Value::Array(vec![
        text("finished"),
        Value::Array(vec![text("CANCELLED"), text("NO"), Value::Int(1), text("")]),
    ]);

    assert_eq!(
        result_of(reply).unwrap(),
        CancelResult::Finished {
            call_id: call_id(),
            outcome: Outcome {
                code: OutcomeCode::Cancelled.into(),
                executed: Executed::No.into(),
                attempts: 1,
                call_id: CALL.to_owned(),
                ..Outcome::default()
            },
        }
    );
}

#[test]
fn a_finished_call_without_an_outcome_is_unexpected() {
    let reply = Value::Array(vec![text("finished"), Value::Array(Vec::new())]);

    let error = result_of(reply).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "cancel",
            expected: "the outcome of a finished call",
            found: "array([])".to_owned(),
        }
    );
}

#[test]
fn an_unknown_cancel_reply_is_unexpected() {
    let error = result_of(Value::Array(vec![text("ignored")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "cancel",
            expected: "a known reply tag",
            found: "bulk-string('\"ignored\"')".to_owned(),
        }
    );
}
