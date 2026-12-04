use std::time::Duration;

use ostrel_proto::identifiers::{CallId, GroupName, GroupNameError, OpId, Ts};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};

use super::*;
use crate::types::{DedupSpec, NewCall, RevisionNumber};

fn op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().unwrap()
}

fn call() -> NewCall {
    let call_id = CallId::generate();
    let op = op();
    NewCall {
        call_id,
        op: op.clone(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op.to_string(),
            revision: 3,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            idempotency_key: "order-42".to_owned(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                attempt_timeout_ms: Some(20),
                progress_interval_ms: Some(10),
                result_retention_ms: 900_000,
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        deadline: Ts::try_from(2_000_000).unwrap(),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
    }
}

#[test]
fn a_valid_call_is_parsed_into_the_values_the_backend_uses() {
    let call = call();

    let validated = ValidatedCall::try_from(&call).unwrap();

    assert_eq!(
        validated,
        ValidatedCall {
            revision: RevisionNumber::try_from(3).unwrap(),
            exchange_pattern: ExchangePattern::RequestResponse,
            idempotency_key: Some("order-42".to_owned()),
            attempt_timeout: Some(Duration::from_millis(20)),
            progress_interval: Some(Duration::from_millis(10)),
            stop_grace: None,
            result_retention: Duration::from_mins(15),
            target_group: None,
        }
    );
}

#[test]
fn the_group_a_call_is_pinned_to_is_parsed_once() {
    let mut call = call();
    "tenant-acme".clone_into(&mut call.record.pinned_group);

    let validated = ValidatedCall::try_from(&call).unwrap();

    assert_eq!(
        validated.target_group,
        Some("tenant-acme".parse::<GroupName>().unwrap())
    );
}

#[test]
fn a_record_whose_pinned_group_is_not_a_group_name_is_rejected_naming_it() {
    let mut call = call();
    "Not A Group".clone_into(&mut call.record.pinned_group);

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::PinnedGroupNotAGroup {
            call_id: call.call_id,
            named: "Not A Group".to_owned(),
            error: GroupNameError::InvalidFirstCharacter { character: 'N' },
        })
    );
}

#[test]
fn a_record_naming_another_call_is_rejected_naming_both() {
    let other = CallId::generate();
    let mut call = call();
    call.record.call_id = other.to_string();

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::OtherCall {
            call_id: call.call_id,
            named: other.to_string(),
        })
    );
}

#[test]
fn a_record_naming_another_op_is_rejected_naming_both() {
    let mut call = call();
    call.record.op_id = "acme.orders.v1.Orders/Ship".to_owned();

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::OtherOp {
            call_id: call.call_id,
            op: call.op,
            named: "acme.orders.v1.Orders/Ship".to_owned(),
        })
    );
}

#[test]
fn a_record_of_revision_zero_is_rejected() {
    let mut call = call();
    call.record.revision = 0;

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::RevisionZero {
            call_id: call.call_id,
        })
    );
}

#[test]
fn a_record_without_a_known_exchange_pattern_is_rejected_naming_the_value() {
    let mut call = call();
    call.record.exchange_pattern = 9;

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::UnknownExchangePattern {
            call_id: call.call_id,
            value: 9,
        })
    );
}

#[test]
fn a_record_without_a_policy_snapshot_is_rejected() {
    let mut call = call();
    call.record.policy = None;

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::NoPolicy {
            call_id: call.call_id,
        })
    );
}

#[test]
fn a_policy_snapshot_without_a_known_dispatch_is_rejected_naming_the_value() {
    let mut call = call();
    call.record.policy.as_mut().unwrap().dispatch = 9;

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::UnknownDispatch {
            call_id: call.call_id,
            value: 9,
        })
    );
}

#[test]
fn a_zero_attempt_timer_is_rejected_naming_the_timer() {
    let mut call = call();
    call.record.policy.as_mut().unwrap().attempt_timeout_ms = Some(0);

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::ZeroAttemptTimeout {
            call_id: call.call_id,
        })
    );
}

#[test]
fn a_zero_progress_interval_is_rejected_naming_the_timer() {
    let mut call = call();
    call.record.policy.as_mut().unwrap().progress_interval_ms = Some(0);

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::ZeroProgressInterval {
            call_id: call.call_id,
        })
    );
}

#[test]
fn a_call_with_an_unsupported_feature_is_rejected_naming_it() {
    let mut call = call();
    call.dedup = Some(DedupSpec {
        scope_hash: [1; 32],
        key_hash: [2; 32],
        request_hash: [3; 32],
    });

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::Unsupported {
            call_id: call.call_id,
            feature: UnsupportedFeature::Dedup,
        })
    );
}

#[test]
fn a_cancel_reason_of_256_characters_is_accepted() {
    let reason = CancelReason::try_from("é".repeat(256)).unwrap();

    assert_eq!(reason.as_str(), "é".repeat(256));
}

#[test]
fn a_cancel_reason_of_257_characters_is_rejected_naming_the_count() {
    assert_eq!(
        CancelReason::try_from("é".repeat(257)),
        Err(CancelReasonError::TooLong { characters: 257 })
    );
}

#[test]
fn a_ttl_is_validated_once_as_a_non_zero_whole_number_of_microseconds() {
    assert_eq!(Ttl::new(Duration::ZERO), Err(TtlError::Zero));
    assert_eq!(
        Ttl::new(Duration::from_nanos(1)),
        Err(TtlError::NotWholeMicroseconds {
            ttl: Duration::from_nanos(1),
        })
    );
    assert_eq!(Ttl::new(Duration::from_micros(12)).unwrap().micros(), 12);
}

#[test]
fn an_expiry_outside_backend_time_is_rejected_with_its_start_and_ttl() {
    let now = Ts::try_from(i64::MAX).unwrap();
    let ttl = Duration::from_secs(1);

    assert_eq!(
        expires_at(now, ttl),
        Err(TtlError::OutOfRange { from: now, ttl })
    );
}
