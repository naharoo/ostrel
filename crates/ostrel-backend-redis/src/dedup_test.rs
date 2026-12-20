use ostrel_backend::types::{DedupRecordState, dedup_hash};
use ostrel_gateway_proto::identifiers::CallId;
use redis::Value;

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{create, ts};

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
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

#[test]
fn a_hash_is_written_as_lowercase_hex_and_read_back() {
    let hash: [u8; 32] = std::array::from_fn(|index| u8::try_from(index).unwrap() * 8);

    let written = hex(&hash);

    assert_eq!(
        written,
        "0008101820283038404850586068707880889098a0a8b0b8c0c8d0d8e0e8f0f8"
    );
    assert_eq!(parse_hash(&written), Some(hash));
}

#[test]
fn text_that_is_not_the_hex_of_a_hash_is_not_read_as_one() {
    for text in [
        "",
        "ab",
        &"ab".repeat(31),
        &"ab".repeat(33),
        &"AB".repeat(32),
        &"zz".repeat(32),
    ] {
        assert_eq!(parse_hash(text), None, "{text:?}");
    }
}

#[test]
fn a_record_is_named_by_its_op_and_the_hex_of_its_scope_and_key_hashes() {
    let name = record_name(&create(), &[0xab; 32], &[0xcd; 32]);

    assert_eq!(
        name,
        format!(
            "{}:{}:{}",
            crate::test_support::CREATE,
            "ab".repeat(32),
            "cd".repeat(32)
        )
    );
}

#[test]
fn a_claim_is_the_record_name_the_request_hash_and_the_terms_of_the_policy() {
    let spec = DedupSpec::of("tenant:acme", "order-17", [7; 32]);
    let terms = DedupTerms {
        window: std::time::Duration::from_secs(3600),
        max_cached_result_bytes: 256,
    };

    let args = DedupClaim::of(&create(), &spec, terms).push_args(ScriptArgs::new());

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(record_name(&create(), &spec.scope_hash, &spec.key_hash))
            .text("07".repeat(32))
            .text(3_600_000_000_u64)
            .text(256)
    );
}

#[test]
fn no_claim_is_four_empty_arguments() {
    assert_eq!(
        DedupClaim::none_args(ScriptArgs::new()),
        ScriptArgs::new().text("").text("").text("").text("")
    );
}

#[test]
fn a_lookup_names_the_record_of_an_op_scope_and_key() {
    let lookup = DedupLookup::new(&create(), "tenant:acme", "order-17");

    assert_eq!(
        lookup.args(),
        ScriptArgs::new().text(record_name(
            &create(),
            &dedup_hash("tenant:acme"),
            &dedup_hash("order-17"),
        ))
    );
}

fn record_reply(state: &str, cached: &str, expires_at: Value) -> Value {
    Value::Array(vec![
        text("record"),
        text(&CALL_ID.to_string()),
        text(&"07".repeat(32)),
        text(state),
        text(cached),
        Value::Int(1_000),
        expires_at,
    ])
}

static CALL_ID: std::sync::LazyLock<CallId> = std::sync::LazyLock::new(CallId::generate);

#[test]
fn no_record_is_read_as_none() {
    assert_eq!(
        DedupLookup::record(Value::Array(vec![text("absent")])).unwrap(),
        None
    );
}

#[test]
fn an_in_flight_record_is_read_without_an_expiry() {
    let record = DedupLookup::record(record_reply("IN_FLIGHT", "", nothing()))
        .unwrap()
        .unwrap();

    assert_eq!(
        record,
        DedupRecord {
            call_id: *CALL_ID,
            request_hash: [7; 32],
            state: DedupRecordState::InFlight,
            admitted_at: ts(1_000),
            expires_at: None,
        }
    );
}

#[test]
fn a_completed_record_is_read_with_whether_its_result_is_cached_and_its_expiry() {
    for (cached, expected) in [("1", true), ("0", false)] {
        let record = DedupLookup::record(record_reply(
            "COMPLETED",
            cached,
            Value::Array(vec![Value::Int(9_000)]),
        ))
        .unwrap()
        .unwrap();

        assert_eq!(
            record.state,
            DedupRecordState::Completed { cached: expected }
        );
        assert_eq!(record.expires_at, Some(ts(9_000)));
    }
}

#[test]
fn a_record_in_an_unknown_state_or_with_a_bad_hash_is_unexpected() {
    let unknown_state = DedupLookup::record(record_reply("PENDING", "", nothing())).unwrap_err();
    let bad_hash = DedupLookup::record(Value::Array(vec![
        text("record"),
        text(&CALL_ID.to_string()),
        text("07"),
        text("IN_FLIGHT"),
        text(""),
        Value::Int(1_000),
        nothing(),
    ]))
    .unwrap_err();
    let completed_without_cached =
        DedupLookup::record(record_reply("COMPLETED", "", nothing())).unwrap_err();

    for error in [&unknown_state, &bad_hash, &completed_without_cached] {
        assert!(
            matches!(
                internal(error),
                RedisBackendError::UnexpectedReply {
                    script: "dedup_record",
                    ..
                }
            ),
            "{error:?}"
        );
    }
}

#[test]
fn an_unknown_tag_is_unexpected() {
    let error = DedupLookup::record(Value::Array(vec![text("nothing")])).unwrap_err();

    assert!(matches!(
        internal(&error),
        RedisBackendError::UnexpectedReply {
            script: "dedup_record",
            ..
        }
    ));
}
