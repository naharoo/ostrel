use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, GroupName, GroupNameError, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::Ts;

use super::*;
use crate::BackendError;
use crate::types::SpanId;
use ostrel_proto::ostrel::internal::v1::policy_snapshot;

use std::num::NonZeroU32;

use crate::types::{
    DedupSpec, NewCall, QuotaCheck, QuotaTerms, QuotaTermsError, RateTerms, RevisionNumber,
    quota_key_hash,
};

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
        forwarded_token: None,
        deadline: Ts::try_from(2_000_000).unwrap(),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: SpanId::try_from([1; 8]).unwrap(),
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
            dispatch: Dispatch::Unicast,
            idempotency_key: Some("order-42".to_owned()),
            attempt_timeout: Some(Duration::from_millis(20)),
            progress_interval: Some(Duration::from_millis(10)),
            stop_grace: None,
            result_retention: Duration::from_mins(15),
            quotas: Vec::new(),
            pinned_group: None,
            dedup: None,
            group_limits: GroupLimits::default(),
            stream_idle_timeout: None,
        }
    );
}

fn streaming_call(idle_timeout_ms: u64) -> NewCall {
    let mut call = call();
    call.record.exchange_pattern = ExchangePattern::Channel.into();
    call.record.policy.as_mut().unwrap().stream = Some(policy_snapshot::Stream {
        window_items: 8,
        window_bytes: 4096,
        max_item_bytes: 1024,
        max_items: None,
        idle_timeout_ms,
        validate_items: true,
    });
    call
}

#[test]
fn the_idle_timeout_of_a_streaming_policy_is_parsed_once() {
    let validated = ValidatedCall::try_from(&streaming_call(30_000)).unwrap();

    assert_eq!(validated.stream_idle_timeout, Some(Duration::from_secs(30)));
}

#[test]
fn a_streaming_policy_with_an_idle_timeout_of_zero_has_none() {
    let validated = ValidatedCall::try_from(&streaming_call(0)).unwrap();

    assert_eq!(validated.stream_idle_timeout, None);
}

#[test]
fn the_group_a_call_is_pinned_to_is_parsed_once() {
    let mut call = call();
    "tenant-acme".clone_into(&mut call.record.pinned_group);

    let validated = ValidatedCall::try_from(&call).unwrap();

    assert_eq!(
        validated.pinned_group,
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
fn a_call_with_group_limits_carries_them_parsed() {
    let mut call = call();
    call.record.policy.as_mut().unwrap().group_max_in_flight = Some(policy_snapshot::GroupLimits {
        default_limit: Some(2),
        per_group: std::collections::HashMap::from([("blue".to_owned(), 1)]),
    });

    let validated = ValidatedCall::try_from(&call).unwrap();

    assert_eq!(
        validated.group_limits,
        GroupLimits::parse(
            call.record
                .policy
                .as_ref()
                .unwrap()
                .group_max_in_flight
                .as_ref()
        )
        .unwrap()
    );
    assert!(!validated.group_limits.is_unlimited());
}

#[test]
fn a_call_without_group_limits_is_unlimited() {
    assert!(
        ValidatedCall::try_from(&call())
            .unwrap()
            .group_limits
            .is_unlimited()
    );
}

#[test]
fn a_group_limit_that_cannot_be_enforced_is_rejected_naming_it() {
    let mut call = call();
    call.record.policy.as_mut().unwrap().group_max_in_flight = Some(policy_snapshot::GroupLimits {
        default_limit: Some(0),
        per_group: std::collections::HashMap::new(),
    });

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::GroupLimits {
            call_id: call.call_id,
            error: GroupLimitsError::ZeroDefault,
        })
    );
    assert_eq!(
        BackendError::from(ValidatedCall::try_from(&call).unwrap_err()).to_string(),
        format!(
            "backend rejected the request as invalid: the policy snapshot of call {} has group limits that cannot be enforced: the default group limit is zero, which would let no attempt run",
            call.call_id
        )
    );
}

fn rate(name: &str, rate_per_second: f64, burst: u32) -> QuotaCheck {
    QuotaCheck::Rate {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "acme"),
        rate_per_second,
        burst,
    }
}

fn slots(name: &str, max_in_flight: u32) -> QuotaCheck {
    QuotaCheck::Concurrency {
        name: name.to_owned(),
        key_hash: quota_key_hash(name, "acme"),
        max_in_flight,
    }
}

#[test]
fn a_call_with_quotas_is_parsed_with_the_terms_of_each_in_order() {
    let mut call = call();
    call.quotas = vec![rate("tenant-rate", 10.0, 3), slots("tenant-calls", 4)];

    let quotas = ValidatedCall::try_from(&call).unwrap().quotas;

    assert_eq!(
        quotas,
        vec![
            QuotaTerms::Rate {
                name: "tenant-rate".to_owned(),
                key_hash: quota_key_hash("tenant-rate", "acme"),
                terms: RateTerms::new(10.0, 3).unwrap(),
            },
            QuotaTerms::Concurrency {
                name: "tenant-calls".to_owned(),
                key_hash: quota_key_hash("tenant-calls", "acme"),
                max_in_flight: NonZeroU32::new(4).unwrap(),
            },
        ]
    );
}

#[test]
fn a_call_with_no_quota_has_no_terms() {
    assert_eq!(ValidatedCall::try_from(&call()).unwrap().quotas, vec![]);
}

#[test]
fn a_quota_the_backend_cannot_enforce_is_rejected_naming_the_call_and_the_quota() {
    for (quota, error) in [
        (
            rate("tenant-rate", 0.0, 1),
            QuotaTermsError::RateNotPositive,
        ),
        (rate("tenant-rate", 1.0, 0), QuotaTermsError::ZeroBurst),
        (slots("tenant-calls", 0), QuotaTermsError::ZeroSlots),
    ] {
        let mut call = call();
        call.quotas = vec![slots("fine", 1), quota];

        assert_eq!(
            ValidatedCall::try_from(&call),
            Err(CallRecordError::Quota {
                call_id: call.call_id,
                quota: call.quotas[1].name().to_owned(),
                error,
            })
        );
    }
}

#[test]
fn a_quota_named_twice_with_one_key_is_rejected() {
    let mut call = call();
    call.quotas = vec![rate("tenant-rate", 1.0, 1), rate("tenant-rate", 5.0, 9)];

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::RepeatedQuota {
            call_id: call.call_id,
            quota: "tenant-rate".to_owned(),
        })
    );
}

#[test]
fn two_quotas_of_one_name_with_different_keys_are_two_quotas() {
    let mut call = call();
    call.quotas = vec![
        rate("tenant-rate", 1.0, 1),
        QuotaCheck::Rate {
            name: "tenant-rate".to_owned(),
            key_hash: quota_key_hash("tenant-rate", "globex"),
            rate_per_second: 1.0,
            burst: 1,
        },
    ];

    assert_eq!(ValidatedCall::try_from(&call).unwrap().quotas.len(), 2);
}

fn idempotent_call() -> NewCall {
    let mut call = call();
    call.dedup = Some(DedupSpec::of("tenant:acme", "order-42", [3; 32]));
    call.record.policy.as_mut().unwrap().idempotency = Some(policy_snapshot::Idempotency {
        source: Some(policy_snapshot::idempotency::Source::KeyHeader(true)),
        window_ms: 3_600_000,
        scope: String::new(),
        max_cached_result_bytes: 256,
    });
    call
}

#[test]
fn a_call_that_claims_a_dedup_record_is_parsed_with_the_terms_of_its_policy() {
    let validated = ValidatedCall::try_from(&idempotent_call()).unwrap();

    assert_eq!(
        validated.dedup,
        Some(DedupTerms {
            window: Duration::from_hours(1),
            max_cached_result_bytes: 256,
        })
    );
}

#[test]
fn a_call_that_claims_no_dedup_record_has_no_terms_whatever_its_policy_says() {
    let mut call = idempotent_call();
    call.dedup = None;

    assert_eq!(ValidatedCall::try_from(&call).unwrap().dedup, None);
}

#[test]
fn a_dedup_claim_without_an_idempotency_policy_is_rejected() {
    let mut call = idempotent_call();
    call.record.policy.as_mut().unwrap().idempotency = None;

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::DedupWithoutPolicy {
            call_id: call.call_id,
        })
    );
}

#[test]
fn a_dedup_claim_with_a_zero_window_is_rejected() {
    let mut call = idempotent_call();
    call.record
        .policy
        .as_mut()
        .unwrap()
        .idempotency
        .as_mut()
        .unwrap()
        .window_ms = 0;

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::ZeroDedupWindow {
            call_id: call.call_id,
        })
    );
}

#[test]
fn a_dedup_claim_whose_record_has_no_idempotency_key_is_rejected() {
    let mut call = idempotent_call();
    call.record.idempotency_key.clear();

    assert_eq!(
        ValidatedCall::try_from(&call),
        Err(CallRecordError::DedupWithoutKey {
            call_id: call.call_id,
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

#[test]
fn a_call_with_an_empty_forwarded_token_is_refused_naming_the_call_and_not_the_token() {
    let call = NewCall {
        forwarded_token: Some(crate::types::ForwardedToken::new(bytes::Bytes::new())),
        ..call()
    };

    let refused = ValidatedCall::try_from(&call).unwrap_err();

    assert_eq!(
        refused,
        CallRecordError::EmptyForwardedToken {
            call_id: call.call_id
        }
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "call {} carries a forwarded token that is empty",
            call.call_id
        )
    );
}

#[test]
fn a_call_with_a_forwarded_token_is_valid_and_its_token_is_no_part_of_the_sameness_of_a_send() {
    let sent = NewCall {
        forwarded_token: Some(crate::types::ForwardedToken::new(
            bytes::Bytes::from_static(b"eyJ.a.b"),
        )),
        ..call()
    };
    let sent_again_after_the_call_ended = NewCall {
        forwarded_token: None,
        ..sent.clone()
    };

    assert!(ValidatedCall::try_from(&sent).is_ok());
    assert!(sent.is_the_same_call_as(&sent_again_after_the_call_ended));
}
