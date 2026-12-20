use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{ClaimContinuation, ClaimId, RevisionNumber, SessionId};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use prost::Message as _;

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{create, sample_call, ts};

const SPAN: &str = "00f067aa0ba902b7";
const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const CONTINUATION: &str =
    r#"{"r":"r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f","q":{"queue":["31000","inv-3"],"other":"e"}}"#;

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn request() -> ClaimRequest {
    ClaimRequest {
        claim_id: ClaimId::try_from("claim-1").unwrap(),
        reg_id: REG.parse().unwrap(),
        session_id: SessionId::try_from("s1").unwrap(),
        node_id: NODE.parse().unwrap(),
        max: 3,
        lease_ttl: Duration::from_secs(30),
        continuation: None,
    }
}

fn detail(error: BackendError) -> String {
    match error {
        BackendError::Invalid { detail } | BackendError::Conflict { detail } => detail,
        BackendError::NotExecuted { .. }
        | BackendError::Ambiguous { .. }
        | BackendError::Internal { .. } => panic!("expected a detailed rejection, got {error:?}"),
    }
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

/// A claimed invocation's row: its attempt, its call's deadline and the call's stored record.
fn claimed_row(record: &CallRecordInit, attempt: i64) -> Value {
    Value::Array(vec![
        text(&record.call_id),
        text(""),
        Value::Int(attempt),
        Value::Int(61_000_000),
        Value::BulkString(record.encode_to_vec()),
        text(SPAN),
        text(""),
    ])
}

fn claimed(rows: Vec<Value>) -> Value {
    Value::Array(vec![
        text("claimed"),
        Value::Int(31_000),
        Value::Array(rows),
        text(""),
        Value::Int(0),
    ])
}

fn claimed_at_the_bound(rows: Vec<Value>) -> Value {
    Value::Array(vec![
        text("claimed"),
        Value::Int(31_000),
        Value::Array(rows),
        text(CONTINUATION),
        Value::Int(0),
    ])
}

fn answer(reply: Value) -> Result<Claimed> {
    let request = request();
    Claiming::new(&request)?.claimed(reply)
}

fn invocations(reply: Value) -> Result<Vec<Invocation>> {
    answer(reply).map(|claimed| claimed.invocations)
}

#[test]
fn claim_sends_the_request_and_the_replay_window_in_microseconds() {
    let request = request();

    let args = Claiming::new(&request).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text("claim-1")
            .text(REG)
            .text("s1")
            .text(NODE)
            .text(3)
            .text(30_000_000)
            .text(60_000_000)
            .text(256)
            .text("")
    );
}

#[test]
fn a_claim_of_no_invocation_is_invalid() {
    let request = ClaimRequest {
        max: 0,
        ..request()
    };

    let error = Claiming::new(&request).unwrap_err();

    assert_eq!(
        detail(error),
        "a claim needs a max of at least one invocation"
    );
}

#[test]
fn a_claim_with_a_lease_the_backend_cannot_represent_is_invalid() {
    for (lease_ttl, expected) in [
        (Duration::ZERO, "a ttl must be longer than zero"),
        (
            Duration::from_nanos(1),
            "a ttl of 1ns is not a whole number of microseconds",
        ),
    ] {
        let request = ClaimRequest {
            lease_ttl,
            ..request()
        };

        let error = Claiming::new(&request).unwrap_err();

        assert_eq!(detail(error), expected);
    }
}

#[test]
fn a_claimed_invocation_carries_its_call_and_the_claims_lease() {
    let call = sample_call();
    let mut record = call.record.clone();
    "order-42".clone_into(&mut record.idempotency_key);

    let claimed = invocations(claimed(vec![claimed_row(&record, 2)])).unwrap();

    assert_eq!(
        claimed,
        vec![Invocation {
            attempt_ref: AttemptRef {
                call_id: call.call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::try_from(2).unwrap(),
            },
            op: create(),
            revision: RevisionNumber::try_from(3).unwrap(),
            exchange_pattern: ExchangePattern::RequestResponse,
            deadline: ts(61_000_000),
            idempotency_key: Some("order-42".to_owned()),
            payload: Bytes::from_static(b"request"),
            metadata: Bytes::from_static(b"metadata"),
            forward: Bytes::from_static(b"forward"),
            forwarded_token: None,
            trace: TraceContext {
                traceparent: "traceparent".to_owned(),
                tracestate: String::new(),
                baggage: String::new(),
            },
            lease_expires_at: ts(31_000),
            tenant: call.record.tenant,
            declared_errors: Vec::new(),
            progress_interval: None,
            attempt_deadline: None,
            attempt_span_id: SPAN.parse().unwrap(),
            encrypt_payloads: false,
        }]
    );
}

fn claimed_with_lease_ending_at(rows: Vec<Value>, micros: i64) -> Value {
    Value::Array(vec![
        text("claimed"),
        Value::Int(micros),
        Value::Array(rows),
        text(""),
        Value::Int(0),
    ])
}

fn with_policy(adjust: impl FnOnce(&mut PolicySnapshot)) -> CallRecordInit {
    let mut record = sample_call().record;
    adjust(record.policy.get_or_insert_with(PolicySnapshot::default));
    record
}

#[test]
fn a_claimed_invocation_carries_the_declared_errors_and_the_progress_interval_of_its_policy() {
    let record = with_policy(|policy| {
        policy.errors = vec![
            "acme.orders.v1.OutOfStock".to_owned(),
            "acme.orders.v1.Gone".to_owned(),
        ];
        policy.progress_interval_ms = Some(10_000);
    });

    let claimed = invocations(claimed(vec![claimed_row(&record, 1)])).unwrap();

    assert_eq!(
        (
            claimed[0].declared_errors.clone(),
            claimed[0].progress_interval
        ),
        (
            vec![
                "acme.orders.v1.OutOfStock".to_owned(),
                "acme.orders.v1.Gone".to_owned()
            ],
            Some(Duration::from_secs(10))
        )
    );
}

#[test]
fn the_deadline_of_a_claimed_attempt_is_the_claim_plus_the_attempt_timeout() {
    let record = with_policy(|policy| policy.attempt_timeout_ms = Some(20_000));

    let claimed = invocations(claimed_with_lease_ending_at(
        vec![claimed_row(&record, 1)],
        31_000_000,
    ))
    .unwrap();

    assert_eq!(claimed[0].attempt_deadline, Some(ts(21_000_000)));
}

#[test]
fn a_claimed_attempt_of_a_call_without_an_attempt_timeout_has_no_deadline() {
    let record = with_policy(|policy| policy.attempt_timeout_ms = None);

    let claimed = invocations(claimed_with_lease_ending_at(
        vec![claimed_row(&record, 1)],
        31_000_000,
    ))
    .unwrap();

    assert_eq!(claimed[0].attempt_deadline, None);
}

#[test]
fn a_call_without_an_idempotency_key_or_trace_is_delivered_without_them() {
    let mut record = sample_call().record;
    record.trace = None;

    let claimed = invocations(claimed(vec![claimed_row(&record, 1)])).unwrap();

    assert_eq!(
        claimed
            .iter()
            .map(|invocation| (invocation.idempotency_key.clone(), invocation.trace.clone()))
            .collect::<Vec<_>>(),
        vec![(None, TraceContext::default())]
    );
}

#[test]
fn invocations_are_returned_in_the_order_claimed() {
    let first = sample_call().record;
    let second = sample_call().record;

    let claimed = invocations(claimed(vec![
        claimed_row(&first, 1),
        claimed_row(&second, 1),
    ]))
    .unwrap();

    assert_eq!(
        claimed
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id.to_string())
            .collect::<Vec<_>>(),
        vec![first.call_id, second.call_id]
    );
}

#[test]
fn a_claim_that_took_nothing_is_empty() {
    assert_eq!(invocations(claimed(Vec::new())).unwrap(), Vec::new());
}

#[test]
fn a_claim_that_stopped_at_the_bound_answers_its_continuation_and_one_that_did_not_answers_none() {
    let record = with_policy(|policy| policy.attempt_timeout_ms = None);

    let stopped = answer(claimed_at_the_bound(Vec::new())).unwrap();
    let complete = answer(claimed(vec![claimed_row(&record, 1)])).unwrap();

    assert_eq!(
        (stopped.continuation, complete.continuation),
        (
            Some(ClaimContinuation::try_from(CONTINUATION).unwrap()),
            None
        )
    );
}

#[test]
fn a_reply_says_whether_the_claim_passed_over_an_invocation_another_registration_may_take() {
    for (flag, expected) in [(0, false), (1, true)] {
        let reply = Value::Array(vec![
            text("claimed"),
            Value::Int(31_000),
            Value::Array(Vec::new()),
            text(""),
            Value::Int(flag),
        ]);

        assert_eq!(answer(reply).unwrap().passed_over, expected, "flag {flag}");
    }
}

#[test]
fn a_reply_without_its_passed_over_flag_is_unexpected() {
    let reply = Value::Array(vec![
        text("claimed"),
        Value::Int(31_000),
        Value::Array(Vec::new()),
        text(""),
    ]);

    let error = answer(reply).unwrap_err();

    assert!(matches!(error, BackendError::Internal { .. }), "{error:?}");
}

#[test]
fn a_reply_without_its_continuation_is_unexpected() {
    let reply = Value::Array(vec![
        text("claimed"),
        Value::Int(31_000),
        Value::Array(Vec::new()),
    ]);

    let error = answer(reply).unwrap_err();

    assert!(matches!(error, BackendError::Internal { .. }), "{error:?}");
}

#[test]
fn a_claim_sends_the_continuation_it_carries_after_the_bound() {
    let request = ClaimRequest {
        continuation: Some(ClaimContinuation::try_from(CONTINUATION).unwrap()),
        ..request()
    };

    let args = Claiming::new(&request).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text("claim-1")
            .text(REG)
            .text("s1")
            .text(NODE)
            .text(3)
            .text(30_000_000)
            .text(60_000_000)
            .text(256)
            .text(CONTINUATION)
    );
}

#[test]
fn a_continuation_that_is_not_the_text_the_script_hands_out_for_the_registration_is_invalid() {
    let other = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70";
    let refused = [
        "garbled".to_owned(),
        "[]".to_owned(),
        r#"{"r":"r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"}"#.to_owned(),
        r#"{"q":{}}"#.to_owned(),
        format!(r#"{{"r":"{REG}","q":[]}}"#),
        format!(r#"{{"r":"{REG}","q":{{"queue":"x"}}}}"#),
        format!(r#"{{"r":"{REG}","q":{{"queue":["1"]}}}}"#),
        format!(r#"{{"r":"{REG}","q":{{"queue":["one","inv"]}}}}"#),
        format!(r#"{{"r":"{REG}","q":{{"queue":[1,"inv"]}}}}"#),
        format!(r#"{{"r":"{REG}","q":{{"queue":["1","inv","more"]}}}}"#),
        format!(r#"{{"r":"{REG}","q":{{}},"extra":1}}"#),
        format!(r#"{{"r":"{other}","q":{{"queue":"e"}}}}"#),
    ];

    for text in refused {
        let request = ClaimRequest {
            continuation: Some(ClaimContinuation::try_from(text.clone()).unwrap()),
            ..request()
        };

        let error = Claiming::new(&request).unwrap_err();

        assert!(
            matches!(error, BackendError::Invalid { .. }),
            "{text}: {error:?}"
        );
        assert_eq!(
            detail(error),
            format!("{text:?} is not a continuation handed out by a claim of registration {REG}")
        );
    }
}

#[test]
fn a_continuation_naming_a_queue_the_registration_does_not_serve_is_invalid() {
    let handed_out = format!(r#"{{"r":"{REG}","q":{{"queue":"e"}}}}"#);
    let request = ClaimRequest {
        continuation: Some(ClaimContinuation::try_from(handed_out.clone()).unwrap()),
        ..request()
    };

    let error = Claiming::new(&request)
        .unwrap()
        .claimed(Value::Array(vec![text("not_served")]))
        .unwrap_err();

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
    assert_eq!(
        detail(error),
        format!("{handed_out:?} is not a continuation handed out by a claim of registration {REG}")
    );
}

#[test]
fn a_claim_id_reused_for_another_claim_is_a_conflict() {
    let error = invocations(Value::Array(vec![text("reused")])).unwrap_err();

    assert!(matches!(error, BackendError::Conflict { .. }), "{error:?}");
    assert_eq!(detail(error), "claim claim-1 was made as another claim");
}

#[test]
fn a_lease_ending_beyond_the_time_range_is_invalid() {
    let error = invocations(Value::Array(vec![
        text("beyond_time_range"),
        Value::Int(42),
    ]))
    .unwrap_err();

    assert_eq!(
        detail(error),
        "a ttl of 30s from 42 ends beyond the backend time range"
    );
}

#[test]
fn a_stored_record_that_does_not_describe_a_deliverable_call_is_unexpected() {
    let undecodable = Value::Array(vec![
        text("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"),
        text(""),
        Value::Int(1),
        Value::Int(61_000_000),
        Value::BulkString(vec![0xff]),
    ]);
    let with_record = |change: fn(&mut CallRecordInit)| {
        let mut record = sample_call().record;
        change(&mut record);
        claimed_row(&record, 1)
    };
    let cases = [
        (
            undecodable,
            "an encoded ostrel.internal.v1.CallRecordInit",
            "bulk-string(<1 bytes>)".to_owned(),
        ),
        (
            with_record(|record| "not an op".clone_into(&mut record.op_id)),
            "an op id",
            "bulk-string(<9 bytes>)".to_owned(),
        ),
        (
            with_record(|record| record.revision = 0),
            "a revision number",
            "int(0)".to_owned(),
        ),
        (
            with_record(|record| record.exchange_pattern = 0),
            "an exchange pattern",
            "int(0)".to_owned(),
        ),
    ];

    for (row, expected, found) in cases {
        let error = invocations(claimed(vec![row])).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "claim",
                expected,
                found,
            }
        );
    }
}

#[test]
fn an_unknown_claim_outcome_is_unexpected() {
    let error = invocations(Value::Array(vec![text("throttled")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "claim",
            expected: "a known reply tag",
            found: "\"throttled\"".to_owned(),
        }
    );
}

#[test]
fn an_invocation_that_is_not_a_row_is_unexpected() {
    let error = invocations(claimed(vec![Value::Int(1)])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "claim",
            expected: "an array",
            found: "int(1)".to_owned(),
        }
    );
}

#[test]
fn a_claimed_row_whose_span_id_is_not_a_span_id_is_unexpected() {
    let call = sample_call();
    for bad in ["0000000000000000", "not-a-span-id!!!", "00F067AA0BA902B7"] {
        let Value::Array(mut row) = claimed_row(&call.record, 1) else {
            unreachable!("a claimed row is an array");
        };
        row.pop();
        row.pop();
        row.push(text(bad));
        row.push(text(""));

        let error = invocations(claimed(vec![Value::Array(row)])).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "claim",
                expected: "a span id",
                found: format!("bulk-string(<{} bytes>)", bad.len()),
            },
            "{bad}"
        );
    }
}

#[test]
fn a_claimed_invocation_carries_the_forwarded_token_of_its_call() {
    let call = sample_call();
    let Value::Array(mut row) = claimed_row(&call.record, 1) else {
        unreachable!("a claimed row is an array");
    };
    row.pop();
    row.push(text("eyJ.payload.signature"));

    let claimed = invocations(claimed(vec![Value::Array(row)])).unwrap();

    assert_eq!(
        claimed.first().unwrap().forwarded_token,
        Some(ostrel_backend::types::ForwardedToken::new(
            Bytes::from_static(b"eyJ.payload.signature")
        ))
    );
}

#[test]
fn a_claimed_invocation_of_a_call_without_a_token_carries_none() {
    let call = sample_call();

    let claimed = invocations(claimed(vec![claimed_row(&call.record, 1)])).unwrap();

    assert_eq!(claimed.first().unwrap().forwarded_token, None);
}
