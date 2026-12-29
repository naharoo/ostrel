use std::collections::HashMap;
use std::time::Duration;

use ostrel_backend::types::{CallRecordError, DedupRecordState, DedupSpec, Made, QuotaCheck};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::{self, GroupLimits};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use prost::Message as _;

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{sample_call, ts};
use crate::ttl::{MAX_EXACT_INTEGER, TtlError};

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn with_record(change: impl FnOnce(&mut CallRecordInit)) -> NewCall {
    let mut call = sample_call();
    change(&mut call.record);
    call
}

fn with_policy(change: impl FnOnce(&mut PolicySnapshot)) -> NewCall {
    with_record(|record| change(record.policy.as_mut().unwrap()))
}

fn rejection(call: &NewCall) -> AdmissionError {
    match Admitting::new(call) {
        Ok(admitting) => panic!("expected a rejection, got {admitting:?}"),
        Err(error) => error,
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

/// The time the replies of `admit` for a call admitted already say it was admitted at.
const STORED_AT_MICROS: i64 = 1_000_000;

/// What a replay of `call` is answered, with the times of its first admission.
fn replay_of(call: &NewCall) -> Admission {
    Admission::Admitted {
        call_id: call.call_id,
        made: Made::Replay,
        admitted_at: ts(STORED_AT_MICROS),
        deadline: ts(STORED_AT_MICROS + i64::try_from(call.timeout.as_micros()).unwrap()),
    }
}

/// The reply of `admit` for a call id admitted already with `call`'s record, timeout and dispatch grace.
fn stored(call: &NewCall) -> Value {
    Value::Array(vec![
        text("exists"),
        Value::BulkString(call.record.encode_to_vec()),
        Value::Int(i64::try_from(call.timeout.as_micros()).unwrap()),
        Value::Int(i64::try_from(call.dispatch_grace.as_micros()).unwrap()),
        text(""),
        text(""),
        Value::Int(STORED_AT_MICROS),
        Value::Int(STORED_AT_MICROS + i64::try_from(call.timeout.as_micros()).unwrap()),
    ])
}

fn outcome(call: &NewCall, reply: Value) -> Result<Admission> {
    Admitting::new(call)?.outcome(reply)
}

#[test]
fn admit_sends_the_call_its_encoded_record_its_deadline_and_its_grace_in_microseconds() {
    let call = sample_call();

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn admit_sends_the_exchange_pattern_of_the_call_as_its_number() {
    for (pattern, sent) in [
        (ExchangePattern::RequestResponse, 1),
        (ExchangePattern::RequestStream, 2),
        (ExchangePattern::StreamRequest, 3),
        (ExchangePattern::Channel, 4),
    ] {
        let call = with_record(|record| record.exchange_pattern = pattern.into());

        let args = Admitting::new(&call).unwrap().args();

        assert_eq!(
            args,
            ScriptArgs::new()
                .text(call.call_id)
                .text(crate::test_support::CREATE)
                .bytes(&call.record.encode_to_vec())
                .text(60_000_000)
                .text(5_000_000)
                .text("")
                .text("")
                .text("")
                .text(0)
                .text("")
                .text("")
                .text("")
                .text("")
                .text("")
                .text("")
                .text("")
                .text("")
                .text("")
                .text(sent)
                .text("0101010101010101")
                .text("")
                .text("")
                .text(0)
                .bytes(b"")
                .text(0)
                .text("")
                .text(60_000)
                .text(0),
            "{pattern:?}"
        );
    }
}

#[test]
fn admit_sends_the_idle_timeout_of_a_streaming_policy_in_microseconds_and_none_for_other_calls() {
    let streaming = with_policy(|policy| {
        policy.stream = Some(policy_snapshot::Stream {
            idle_timeout_ms: 30_000,
            ..Default::default()
        });
    });
    let idle_less = with_policy(|policy| {
        policy.stream = Some(policy_snapshot::Stream::default());
    });

    let sent = |call: &NewCall| Admitting::new(call).unwrap().args();

    assert_eq!(
        sent(&streaming),
        ScriptArgs::new()
            .text(streaming.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&streaming.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text(30_000_000)
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
    assert_eq!(
        sent(&idle_less),
        ScriptArgs::new()
            .text(idle_less.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&idle_less.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0),
        "an idle timeout of zero is no timeout"
    );
}

#[test]
fn admit_sends_the_node_of_the_callers_stream_before_the_quotas() {
    let call = with_record(|record| record.caller_node = "n_node".to_owned());

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("n_node")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn admit_sends_the_attempt_timers_in_microseconds() {
    let call = with_policy(|policy| {
        policy.attempt_timeout_ms = Some(20);
        policy.progress_interval_ms = Some(10);
    });

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text(20_000)
            .text(10_000)
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn admit_sends_the_stop_grace_in_microseconds() {
    let mut call = sample_call();
    call.record.stop_grace_ms = 5_000;

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text(5_000_000)
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn a_record_that_contradicts_the_call_it_is_admitted_as_is_rejected() {
    let other_call = CallId::generate();
    let call = with_record(|record| record.call_id = other_call.to_string());
    assert_eq!(
        rejection(&call),
        AdmissionError::Record(CallRecordError::OtherCall {
            call_id: call.call_id,
            named: other_call.to_string(),
        })
    );

    let call = with_record(|record| "acme.orders.v1.Orders/Ship".clone_into(&mut record.op_id));
    assert_eq!(
        rejection(&call),
        AdmissionError::Record(CallRecordError::OtherOp {
            call_id: call.call_id,
            op: call.op.clone(),
            named: "acme.orders.v1.Orders/Ship".to_owned(),
        })
    );

    let call = with_record(|record| record.revision = 0);
    assert_eq!(
        rejection(&call),
        AdmissionError::Record(CallRecordError::RevisionZero {
            call_id: call.call_id
        })
    );
}

#[test]
fn a_record_without_a_known_exchange_pattern_is_rejected() {
    for value in [0, 99] {
        let call = with_record(|record| record.exchange_pattern = value);

        assert_eq!(
            rejection(&call),
            AdmissionError::Record(CallRecordError::UnknownExchangePattern {
                call_id: call.call_id,
                value,
            })
        );
    }
}

#[test]
fn a_record_without_a_policy_snapshot_or_a_known_dispatch_is_rejected() {
    let call = with_record(|record| record.policy = None);
    assert_eq!(
        rejection(&call),
        AdmissionError::Record(CallRecordError::NoPolicy {
            call_id: call.call_id
        })
    );

    for value in [0, 99] {
        let call = with_policy(|policy| policy.dispatch = value);

        assert_eq!(
            rejection(&call),
            AdmissionError::Record(CallRecordError::UnknownDispatch {
                call_id: call.call_id,
                value,
            })
        );
    }
}

#[test]
fn a_zero_attempt_timer_is_rejected() {
    let call = with_policy(|policy| policy.attempt_timeout_ms = Some(0));
    assert_eq!(
        rejection(&call),
        AdmissionError::Record(CallRecordError::ZeroAttemptTimeout {
            call_id: call.call_id
        })
    );

    let call = with_policy(|policy| policy.progress_interval_ms = Some(0));
    assert_eq!(
        rejection(&call),
        AdmissionError::Record(CallRecordError::ZeroProgressInterval {
            call_id: call.call_id
        })
    );
}

#[test]
fn an_attempt_timer_of_any_length_is_accepted_as_it_merely_never_comes_due() {
    let call = with_policy(|policy| policy.attempt_timeout_ms = Some(u64::MAX));

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text(u128::from(u64::MAX) * 1_000)
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn a_stop_grace_of_any_length_is_accepted_as_it_merely_never_ends() {
    let mut call = sample_call();
    call.record.stop_grace_ms = u64::MAX;

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text(u128::from(u64::MAX) * 1_000)
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn a_broadcast_call_is_sent_with_its_dispatch() {
    let call = with_policy(|policy| policy.dispatch = Dispatch::Broadcast.into());

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("BROADCAST")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn the_group_limits_of_a_call_are_sent_for_the_claims_that_look_them_up() {
    let call = with_policy(|policy| {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: Some(4),
            per_group: HashMap::from([("default".to_owned(), 1)]),
        });
    });

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(call.timeout.as_micros())
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(r#"{"d":4,"g":{"default":1}}"#)
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn a_group_limit_that_cannot_be_enforced_is_refused_before_anything_is_sent() {
    let call = with_policy(|policy| {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: Some(0),
            per_group: HashMap::new(),
        });
    });

    let error = BackendError::from(Admitting::new(&call).unwrap_err());

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
}

#[test]
fn group_limits_without_a_limit_are_no_limit() {
    let call = with_policy(|policy| policy.group_max_in_flight = Some(GroupLimits::default()));

    assert_eq!(
        Admitting::new(&call).map(|admitting| admitting.args()),
        Ok(ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(call.timeout.as_micros())
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0))
    );
}

#[test]
fn a_dispatch_grace_the_backend_cannot_represent_is_rejected() {
    for (grace, error) in [
        (Duration::ZERO, TtlError::Zero),
        (
            Duration::from_nanos(1),
            TtlError::NotWholeMicroseconds {
                ttl: Duration::from_nanos(1),
            },
        ),
        (
            Duration::from_secs(u64::MAX),
            TtlError::TooLong {
                ttl: Duration::from_secs(u64::MAX),
            },
        ),
    ] {
        let call = NewCall {
            dispatch_grace: grace,
            ..sample_call()
        };

        assert_eq!(rejection(&call), AdmissionError::DispatchGrace(error));
    }
}

#[test]
fn a_timeout_beyond_the_backend_time_range_is_rejected() {
    let at_limit = NewCall {
        timeout: Duration::from_micros(MAX_EXACT_INTEGER.unsigned_abs()),
        ..sample_call()
    };
    assert_eq!(
        Admitting::new(&at_limit).map(|admitting| admitting.args()),
        Ok(ScriptArgs::new()
            .text(at_limit.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&at_limit.record.encode_to_vec())
            .text(at_limit.timeout.as_micros())
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0))
    );

    let beyond = NewCall {
        timeout: Duration::from_micros(MAX_EXACT_INTEGER.unsigned_abs() + 1),
        ..sample_call()
    };
    assert_eq!(
        rejection(&beyond),
        AdmissionError::Timeout(TtlError::TooLong {
            ttl: beyond.timeout
        })
    );
}

#[test]
fn a_rejected_call_is_an_invalid_request_saying_why() {
    let call_id: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap();
    let cases = [
        (
            AdmissionError::Record(CallRecordError::OtherCall {
                call_id,
                named: "c_other".to_owned(),
            }),
            format!("the record of call {call_id} names call \"c_other\""),
        ),
        (
            AdmissionError::Record(CallRecordError::OtherOp {
                call_id,
                op: crate::test_support::create(),
                named: "x".to_owned(),
            }),
            format!(
                "the record of call {call_id} names op \"x\", not acme.orders.v1.Orders/Create"
            ),
        ),
        (
            AdmissionError::Record(CallRecordError::RevisionZero { call_id }),
            format!("the record of call {call_id} names revision 0"),
        ),
        (
            AdmissionError::Record(CallRecordError::UnknownExchangePattern { call_id, value: 9 }),
            format!("the record of call {call_id} has no known exchange pattern: 9"),
        ),
        (
            AdmissionError::Record(CallRecordError::NoPolicy { call_id }),
            format!("the record of call {call_id} has no policy snapshot"),
        ),
        (
            AdmissionError::Record(CallRecordError::UnknownDispatch { call_id, value: 9 }),
            format!("the policy snapshot of call {call_id} has no known dispatch: 9"),
        ),
        (
            AdmissionError::Record(CallRecordError::ZeroAttemptTimeout { call_id }),
            format!("the policy snapshot of call {call_id} has a zero attempt timeout"),
        ),
        (
            AdmissionError::Record(CallRecordError::ZeroProgressInterval { call_id }),
            format!("the policy snapshot of call {call_id} has a zero progress interval"),
        ),
        (
            AdmissionError::Timeout(TtlError::TooLong {
                ttl: Duration::from_micros(MAX_EXACT_INTEGER.unsigned_abs() + 1),
            }),
            format!(
                "the timeout of the call is unusable: a ttl of {:?} is longer than the backend time range",
                Duration::from_micros(MAX_EXACT_INTEGER.unsigned_abs() + 1)
            ),
        ),
        (
            AdmissionError::DispatchGrace(TtlError::Zero),
            "the dispatch grace is unusable: a ttl must be longer than zero".to_owned(),
        ),
    ];

    for (error, expected) in cases {
        let rejected = BackendError::from(error);
        assert!(
            matches!(rejected, BackendError::Invalid { .. }),
            "{rejected:?}"
        );
        assert_eq!(detail(rejected), expected);
    }
}

#[test]
fn a_call_id_admitted_as_another_call_is_a_conflict() {
    let call_id: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap();

    let error = BackendError::from(AdmissionError::Reused { call_id });

    assert!(matches!(error, BackendError::Conflict { .. }), "{error:?}");
    assert_eq!(
        detail(error),
        format!("call {call_id} is already admitted as another call")
    );
}

#[test]
fn a_new_call_is_admitted() {
    let call = sample_call();

    let admission = outcome(
        &call,
        Value::Array(vec![
            text("admitted"),
            Value::Int(7),
            Value::Int(7 + i64::try_from(call.timeout.as_micros()).unwrap()),
        ]),
    )
    .unwrap();

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New,
            admitted_at: ts(7),
            deadline: ts(7 + i64::try_from(call.timeout.as_micros()).unwrap()),
        }
    );
}

#[test]
fn a_replay_of_the_admitted_call_is_admitted() {
    let call = sample_call();

    let admission = outcome(&call, stored(&call)).unwrap();

    assert_eq!(admission, replay_of(&call));
}

#[test]
fn a_call_id_admitted_with_another_record_deadline_or_grace_is_a_conflict() {
    let call = sample_call();
    let admitted_as = [
        NewCall {
            record: CallRecordInit {
                request: b"another request".to_vec(),
                ..call.record.clone()
            },
            ..call.clone()
        },
        NewCall {
            timeout: Duration::from_secs(61),
            ..call.clone()
        },
        NewCall {
            dispatch_grace: Duration::from_secs(6),
            ..call.clone()
        },
    ];

    for other in admitted_as {
        let error = outcome(&call, stored(&other)).unwrap_err();

        assert!(matches!(error, BackendError::Conflict { .. }), "{error:?}");
        assert_eq!(
            detail(error),
            format!("call {} is already admitted as another call", call.call_id)
        );
    }
}

/// The reply layout three gave for a call id admitted already: the record, the absolute deadline in the place
/// where layout four keeps the timeout, the dispatch grace, and the claim and request hash of the dedup record.
/// It has no admission time and no deadline stamped after them.
fn stored_by_layout_three(call: &NewCall) -> Value {
    Value::Array(vec![
        text("exists"),
        Value::BulkString(call.record.encode_to_vec()),
        Value::Int(STORED_AT_MICROS + i64::try_from(call.timeout.as_micros()).unwrap()),
        Value::Int(i64::try_from(call.dispatch_grace.as_micros()).unwrap()),
        text(""),
        text(""),
    ])
}

#[test]
fn a_call_stored_by_layout_three_ends_before_the_admission_time_and_is_an_unexpected_reply_not_a_replay()
 {
    let call = sample_call();

    let error = outcome(&call, stored_by_layout_three(&call)).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "admit",
            expected: "an integer",
            found: "nil".to_owned(),
        }
    );
}

#[test]
fn an_admitted_call_whose_stored_record_does_not_decode_is_unexpected() {
    let call = sample_call();
    let reply = Value::Array(vec![
        text("exists"),
        Value::BulkString(vec![0xff]),
        Value::Int(60_000_000),
        Value::Int(5_000_000),
    ]);

    let error = outcome(&call, reply).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "admit",
            expected: "an encoded ostrel.internal.v1.CallRecordInit",
            found: "bulk-string(<1 bytes>)".to_owned(),
        }
    );
}

#[test]
fn a_dispatch_watchdog_ending_beyond_the_time_range_is_invalid() {
    let call = sample_call();

    let error = outcome(
        &call,
        Value::Array(vec![text("beyond_time_range"), Value::Int(42)]),
    )
    .unwrap_err();

    assert_eq!(
        detail(error),
        "a ttl of 5s from 42 ends beyond the backend time range"
    );
}

#[test]
fn an_unknown_admit_outcome_is_unexpected() {
    let call = sample_call();

    let error = outcome(&call, Value::Array(vec![text("vanished")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "admit",
            expected: "a known reply tag",
            found: "\"vanished\"".to_owned(),
        }
    );
}

#[test]
fn admit_sends_the_result_retention_in_microseconds() {
    let call = with_policy(|policy| policy.result_retention_ms = 900_000);

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(900_000_000)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn a_result_retention_of_any_length_is_accepted_as_it_merely_never_ends() {
    let call = with_policy(|policy| policy.result_retention_ms = u64::MAX);

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(u128::from(u64::MAX) * 1_000)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn admit_sends_the_tenant_scope_and_client_the_calls_listing_filters_on() {
    let mut call = sample_call();
    call.record.tenant = "tenant-a".to_owned();
    call.record.scope = "scope-a".to_owned();
    call.record.client_id = "client-a".to_owned();

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("tenant-a")
            .text("scope-a")
            .text("client-a")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

const SCOPE: &str = "tenant:acme";
const KEY: &str = "order-17";

fn idempotent_call(request: u8) -> NewCall {
    let mut call = with_policy(|policy| {
        policy.idempotency = Some(policy_snapshot::Idempotency {
            source: Some(policy_snapshot::idempotency::Source::KeyHeader(true)),
            window_ms: 3_600_000,
            scope: String::new(),
            max_cached_result_bytes: 256,
        });
    });
    KEY.clone_into(&mut call.record.idempotency_key);
    call.dedup = Some(DedupSpec::of(SCOPE, KEY, [request; 32]));
    call
}

fn hash_text(text: &str) -> String {
    crate::dedup::hex(&ostrel_backend::types::dedup_hash(text))
}

#[test]
fn admit_sends_the_key_the_request_hash_the_window_and_the_cache_limit_of_a_dedup_claim() {
    let call = idempotent_call(7);

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text(format!(
                "{}:{}:{}",
                crate::test_support::CREATE,
                hash_text(SCOPE),
                hash_text(KEY)
            ))
            .text("07".repeat(32))
            .text(3_600_000_000_u64)
            .text(256)
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn a_dedup_claim_its_record_does_not_back_is_rejected() {
    let mut without_policy = idempotent_call(7);
    without_policy.record.policy.as_mut().unwrap().idempotency = None;
    let mut zero_window = idempotent_call(7);
    zero_window
        .record
        .policy
        .as_mut()
        .unwrap()
        .idempotency
        .as_mut()
        .unwrap()
        .window_ms = 0;
    let mut without_key = idempotent_call(7);
    without_key.record.idempotency_key.clear();

    assert_eq!(
        rejection(&without_policy),
        AdmissionError::Record(CallRecordError::DedupWithoutPolicy {
            call_id: without_policy.call_id
        })
    );
    assert_eq!(
        rejection(&zero_window),
        AdmissionError::Record(CallRecordError::ZeroDedupWindow {
            call_id: zero_window.call_id
        })
    );
    assert_eq!(
        rejection(&without_key),
        AdmissionError::Record(CallRecordError::DedupWithoutKey {
            call_id: without_key.call_id
        })
    );
}

/// The reply of `admit` for a call id admitted already, with the identity of the claim it was admitted with.
fn stored_claiming(call: &NewCall) -> Value {
    let spec = call.dedup.unwrap();
    Value::Array(vec![
        text("exists"),
        Value::BulkString(call.record.encode_to_vec()),
        Value::Int(i64::try_from(call.timeout.as_micros()).unwrap()),
        Value::Int(i64::try_from(call.dispatch_grace.as_micros()).unwrap()),
        text(&format!(
            "{}:{}:{}",
            crate::test_support::CREATE,
            hash_text(SCOPE),
            hash_text(KEY)
        )),
        text(&crate::dedup::hex(&spec.request_hash)),
        Value::Int(STORED_AT_MICROS),
        Value::Int(STORED_AT_MICROS + i64::try_from(call.timeout.as_micros()).unwrap()),
    ])
}

#[test]
fn a_call_that_claims_a_key_and_is_sent_again_is_a_replay_only_with_the_same_claim() {
    let call = idempotent_call(7);

    assert_eq!(
        outcome(&call, stored_claiming(&call)).unwrap(),
        replay_of(&call)
    );
    let other_request = NewCall {
        dedup: idempotent_call(8).dedup,
        ..call.clone()
    };
    let error = outcome(&other_request, stored_claiming(&call)).unwrap_err();
    assert_eq!(
        detail(error),
        format!("call {} is already admitted as another call", call.call_id)
    );
    let no_claim = NewCall {
        dedup: None,
        ..call.clone()
    };
    assert!(outcome(&no_claim, stored_claiming(&call)).is_err());
}

fn record_state(name: &str, cached: &str) -> Vec<Value> {
    vec![text(name), text(cached)]
}

#[test]
fn an_attach_is_read_with_the_call_it_attached_to_and_the_state_of_its_record() {
    let call = idempotent_call(7);
    let original = CallId::generate();

    for (state, cached, expected) in [
        ("IN_FLIGHT", "", DedupRecordState::InFlight),
        (
            "COMPLETED",
            "1",
            DedupRecordState::Completed { cached: true },
        ),
        (
            "COMPLETED",
            "0",
            DedupRecordState::Completed { cached: false },
        ),
    ] {
        let mut reply = vec![text("attached"), text(&original.to_string())];
        reply.extend(record_state(state, cached));

        assert_eq!(
            outcome(&call, Value::Array(reply)).unwrap(),
            Admission::Attached {
                call_id: original,
                record_state: expected,
                made: Made::New
            },
            "{state} {cached}"
        );
    }
}

#[test]
fn a_conflict_is_read_with_the_call_it_conflicts_with() {
    let call = idempotent_call(7);
    let original = CallId::generate();

    assert_eq!(
        outcome(
            &call,
            Value::Array(vec![text("conflict"), text(&original.to_string())])
        )
        .unwrap(),
        Admission::Conflict {
            call_id: original,
            made: Made::New
        }
    );
}

fn answered(call: &NewCall, kind: &str, original: CallId, state: &str, cached: &str) -> Value {
    let Value::Array(mut stored) = stored_claiming(call) else {
        unreachable!("a reply is an array");
    };
    let identity = stored.split_off(1);
    let mut reply = vec![
        text("answered"),
        text(kind),
        text(&original.to_string()),
        text(state),
        text(cached),
    ];
    reply.extend(identity.into_iter().take(3));
    reply.push(text(&crate::dedup::hex(&call.dedup.unwrap().request_hash)));
    Value::Array(reply)
}

#[test]
fn an_answer_stored_for_a_call_id_is_a_replay_when_the_same_call_is_sent_again() {
    let call = idempotent_call(7);
    let original = CallId::generate();

    assert_eq!(
        outcome(
            &call,
            answered(&call, "attached", original, "IN_FLIGHT", "")
        )
        .unwrap(),
        Admission::Attached {
            call_id: original,
            record_state: DedupRecordState::InFlight,
            made: Made::Replay
        }
    );
    assert_eq!(
        outcome(&call, answered(&call, "conflict", original, "", "")).unwrap(),
        Admission::Conflict {
            call_id: original,
            made: Made::Replay
        }
    );
}

#[test]
fn an_answer_stored_for_another_request_under_the_call_id_is_a_reused_call_id() {
    let call = idempotent_call(7);
    let other_request = NewCall {
        dedup: idempotent_call(8).dedup,
        ..call.clone()
    };
    let reply = answered(&call, "attached", CallId::generate(), "IN_FLIGHT", "");

    let error = outcome(&other_request, reply).unwrap_err();

    assert_eq!(
        detail(error),
        format!("call {} is already admitted as another call", call.call_id)
    );
}

#[test]
fn a_reply_with_an_unknown_record_state_or_answer_kind_is_unexpected() {
    let call = idempotent_call(7);
    let unknown_state = Value::Array(vec![
        text("attached"),
        text(&CallId::generate().to_string()),
        text("PENDING"),
        text(""),
    ]);
    let unknown_kind = answered(&call, "merged", CallId::generate(), "IN_FLIGHT", "");

    assert!(outcome(&call, unknown_state).is_err());
    assert!(outcome(&call, unknown_kind).is_err());
}

#[test]
fn a_dedup_window_that_ends_beyond_the_time_range_is_invalid() {
    let call = idempotent_call(7);

    let error = outcome(
        &call,
        Value::Array(vec![
            text("dedup_window_beyond_time_range"),
            Value::Int(MAX_EXACT_INTEGER),
        ]),
    )
    .unwrap_err();

    assert!(detail(error).contains("dedup window"));
}

fn quoted(quotas: Vec<QuotaCheck>) -> NewCall {
    NewCall {
        quotas,
        ..sample_call()
    }
}

#[test]
fn admit_sends_each_quota_of_the_call_after_the_dedup_claim() {
    let call = quoted(vec![
        QuotaCheck::Rate {
            name: "tenant-rate".to_owned(),
            key_hash: [1; 32],
            rate_per_second: 10.0,
            burst: 3,
        },
        QuotaCheck::Concurrency {
            name: "tenant-calls".to_owned(),
            key_hash: [2; 32],
            max_in_flight: 4,
        },
    ]);

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("0101010101010101")
            .text("")
            .text("")
            .text(2)
            .text("rate")
            .text("tenant-rate")
            .text(crate::dedup::hex(&[1; 32]))
            .text(100_000)
            .text(200_000)
            .text("slots")
            .text("tenant-calls")
            .text(crate::dedup::hex(&[2; 32]))
            .text(4)
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn a_quota_the_backend_cannot_enforce_is_refused_before_anything_is_sent() {
    let call = quoted(vec![QuotaCheck::Concurrency {
        name: "tenant-calls".to_owned(),
        key_hash: [2; 32],
        max_in_flight: 0,
    }]);

    assert_eq!(
        rejection(&call),
        AdmissionError::Record(CallRecordError::Quota {
            call_id: call.call_id,
            quota: "tenant-calls".to_owned(),
            error: ostrel_backend::types::QuotaTermsError::ZeroSlots,
        })
    );
    assert!(detail(BackendError::from(rejection(&call))).contains("tenant-calls"));
}

#[test]
fn a_throttled_reply_is_the_admission_that_names_the_quota() {
    let call = quoted(Vec::new());
    let reply = Value::Array(vec![
        text("throttled"),
        text("tenant-rate"),
        Value::Int(250_000),
    ]);

    assert_eq!(
        outcome(&call, reply).unwrap(),
        Admission::Throttled {
            quota: "tenant-rate".to_owned(),
            retry_after: Duration::from_millis(250)
        }
    );
}

#[test]
fn a_throttled_reply_with_something_more_is_an_unexpected_reply() {
    let call = quoted(Vec::new());
    let reply = Value::Array(vec![
        text("throttled"),
        text("tenant-rate"),
        Value::Int(1),
        Value::Int(2),
    ]);

    assert!(outcome(&call, reply).is_err());
}

#[test]
fn admit_sends_the_span_id_of_the_call_as_sixteen_hex_digits_before_the_quotas() {
    let call = NewCall {
        span_id: "00f067aa0ba902b7".parse().unwrap(),
        ..sample_call()
    };

    let args = Admitting::new(&call).unwrap().args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(call.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&call.record.encode_to_vec())
            .text(60_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text("")
            .text(1)
            .text("00f067aa0ba902b7")
            .text("")
            .text("")
            .text(0)
            .bytes(b"")
            .text(0)
            .text("")
            .text(60_000)
            .text(0)
    );
}

#[test]
fn admit_sends_the_call_timeout_and_whether_payloads_are_encrypted_last() {
    for (encrypt, sent) in [(true, "1"), (false, "0")] {
        let call = with_policy(|policy| {
            policy.timeout_ms = 123_456;
            policy.encrypt_payloads = encrypt;
        });

        let args = Admitting::new(&call).unwrap().args();

        assert!(
            format!("{args:?}").ends_with(&format!("\"123456\", \"{sent}\"]")),
            "{args:?}"
        );
    }
}

#[test]
fn a_sampled_call_is_sent_with_the_flag_and_its_trace_id_and_another_with_neither() {
    for (flags, sampled, trace_id) in [("01", 1, "0af7651916cd43dd8448eb211c80319c"), ("00", 0, "")]
    {
        let call = with_record(|record| {
            record.trace = Some(ostrel_gateway_proto::ostrel::gateway::v1::TraceContext {
                traceparent: format!(
                    "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-{flags}"
                ),
                tracestate: String::new(),
                baggage: String::new(),
            });
        });

        let args = Admitting::new(&call).unwrap().args();

        assert!(
            format!("{args:?}")
                .ends_with(&format!("\"{sampled}\", \"{trace_id}\", \"60000\", \"0\"]")),
            "flags {flags}: {args:?}"
        );
    }
}
