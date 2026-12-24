use ostrel_backend::BackendError;
use ostrel_backend::types::{CallSelector, CancelRequest};
use ostrel_gateway_proto::identifiers::{CallId, OpId};

use super::*;

fn request(reason: &str) -> CancelRequest {
    CancelRequest {
        reason: reason.to_owned(),
        by: "test".to_owned(),
    }
}

#[test]
fn a_call_id_is_looked_up_as_a_call() {
    let call_id = CallId::generate();

    assert_eq!(
        selected(&CallSelector::CallId(call_id)),
        ("call", call_id.to_string())
    );
}

#[test]
fn an_idempotency_key_is_looked_up_as_the_record_named_by_its_hashes() {
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();

    let (kind, name) = selected(&CallSelector::IdempotencyKey {
        op: op.clone(),
        scope: "client-a".to_owned(),
        key: "key-1".to_owned(),
    });

    assert_eq!(kind, "record");
    assert_eq!(name, record_name_of(&op, "client-a", "key-1"));
    assert!(name.starts_with("acme.orders.v1.Orders/Create:"), "{name}");
}

#[test]
fn a_reason_of_256_characters_is_taken_and_one_of_257_is_invalid() {
    assert!(valid_reason(&request(&"x".repeat(256))).is_ok());

    let error = valid_reason(&request(&"x".repeat(257))).unwrap_err();

    assert!(
        matches!(&error, BackendError::Invalid { detail }
            if detail == "a cancel reason has 257 characters, more than 256"),
        "{error:?}"
    );
}
