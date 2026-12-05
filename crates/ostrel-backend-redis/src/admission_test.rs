use std::collections::HashMap;
use std::time::Duration;

use ostrel_backend::types::{CallRecordError, DedupSpec, Made, QuotaCheck};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use prost::Message as _;

use super::*;
use crate::error::UnsupportedFeature;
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

fn unsupported(call: &NewCall, feature: UnsupportedFeature) -> AdmissionError {
    AdmissionError::Record(CallRecordError::Unsupported {
        call_id: call.call_id,
        feature,
    })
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

/// The reply of `admit` for a call id admitted already with `call`'s record, deadline and dispatch grace.
fn stored(call: &NewCall) -> Value {
    Value::Array(vec![
        text("exists"),
        Value::BulkString(call.record.encode_to_vec()),
        Value::Int(call.deadline.unix_micros()),
        Value::Int(i64::try_from(call.dispatch_grace.as_micros()).unwrap()),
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
            .text(61_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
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
            .text(61_000_000)
            .text(5_000_000)
            .text(20_000)
            .text(10_000)
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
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
            .text(61_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text(5_000_000)
            .text(0)
            .text("")
            .text("")
            .text("")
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
            .text(61_000_000)
            .text(5_000_000)
            .text(u128::from(u64::MAX) * 1_000)
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text("")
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
            .text(61_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text(u128::from(u64::MAX) * 1_000)
            .text(0)
            .text("")
            .text("")
            .text("")
    );
}

#[test]
fn a_call_needing_a_feature_beyond_the_core_loop_is_refused_naming_it() {
    let deduplicated = NewCall {
        dedup: Some(DedupSpec {
            scope_hash: [1; 32],
            key_hash: [2; 32],
            request_hash: [3; 32],
        }),
        ..sample_call()
    };
    let with_quotas = NewCall {
        quotas: vec![QuotaCheck::Concurrency {
            name: "per-client".to_owned(),
            key_hash: [4; 32],
            max_in_flight: 1,
        }],
        ..sample_call()
    };
    let default_limit = with_policy(|policy| {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: Some(1),
            per_group: HashMap::new(),
        });
    });
    let per_group_limit = with_policy(|policy| {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: None,
            per_group: HashMap::from([("default".to_owned(), 1)]),
        });
    });
    let broadcast = with_policy(|policy| policy.dispatch = Dispatch::Broadcast.into());

    for (call, feature) in [
        (deduplicated, UnsupportedFeature::Dedup),
        (with_quotas, UnsupportedFeature::ExactQuotas),
        (default_limit, UnsupportedFeature::GroupMaxInFlight),
        (per_group_limit, UnsupportedFeature::GroupMaxInFlight),
        (broadcast, UnsupportedFeature::Broadcast),
    ] {
        assert_eq!(rejection(&call), unsupported(&call, feature));
    }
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
            .text(call.deadline)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text(""))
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
fn a_deadline_beyond_the_backend_time_range_is_rejected() {
    let at_limit = NewCall {
        deadline: ts(MAX_EXACT_INTEGER),
        ..sample_call()
    };
    assert_eq!(
        Admitting::new(&at_limit).map(|admitting| admitting.args()),
        Ok(ScriptArgs::new()
            .text(at_limit.call_id)
            .text(crate::test_support::CREATE)
            .bytes(&at_limit.record.encode_to_vec())
            .text(at_limit.deadline)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("")
            .text("")
            .text(""))
    );

    let beyond = NewCall {
        deadline: ts(MAX_EXACT_INTEGER + 1),
        ..sample_call()
    };
    assert_eq!(
        rejection(&beyond),
        AdmissionError::DeadlineBeyondRange {
            call_id: beyond.call_id,
            deadline: beyond.deadline,
        }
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
            AdmissionError::DeadlineBeyondRange {
                call_id,
                deadline: ts(MAX_EXACT_INTEGER + 1),
            },
            format!(
                "the deadline 9007199254740993 of call {call_id} is beyond the backend time range"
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
fn an_unsupported_feature_is_an_internal_error_naming_it() {
    let error = BackendError::from(AdmissionError::Record(CallRecordError::Unsupported {
        call_id: CallId::generate(),
        feature: UnsupportedFeature::Broadcast,
    }));

    assert_eq!(
        internal(&error),
        &RedisBackendError::Unsupported {
            feature: UnsupportedFeature::Broadcast
        }
    );
}

#[test]
fn a_new_call_is_admitted() {
    let call = sample_call();

    let admission = outcome(&call, Value::Array(vec![text("admitted")])).unwrap();

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New
        }
    );
}

#[test]
fn a_replay_of_the_admitted_call_is_admitted() {
    let call = sample_call();

    let admission = outcome(&call, stored(&call)).unwrap();

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::Replay
        }
    );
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
            deadline: ts(62_000_000),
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

#[test]
fn an_admitted_call_whose_stored_record_does_not_decode_is_unexpected() {
    let call = sample_call();
    let reply = Value::Array(vec![
        text("exists"),
        Value::BulkString(vec![0xff]),
        Value::Int(61_000_000),
        Value::Int(5_000_000),
    ]);

    let error = outcome(&call, reply).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "admit",
            expected: "an encoded ostrel.internal.v1.CallRecordInit",
            found: "binary-data([255])".to_owned(),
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

    let error = outcome(&call, Value::Array(vec![text("throttled")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "admit",
            expected: "a known reply tag",
            found: "bulk-string('\"throttled\"')".to_owned(),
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
            .text(61_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(900_000_000)
            .text("")
            .text("")
            .text("")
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
            .text(61_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(u128::from(u64::MAX) * 1_000)
            .text("")
            .text("")
            .text("")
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
            .text(61_000_000)
            .text(5_000_000)
            .text("")
            .text("")
            .text("")
            .text(0)
            .text("tenant-a")
            .text("scope-a")
            .text("client-a")
    );
}
