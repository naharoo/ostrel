use std::collections::HashMap;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{DedupTerms, NewCall, QuotaCheck, RevisionNumber};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits;
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};

use super::*;
use crate::MemoryBackendError;
use crate::error::UnsupportedFeature;
use crate::state::calls::AdmitCallError;
use crate::state::test_support::{
    DEDUP_WINDOW_MS, MAX_CACHED_RESULT_BYTES, RESULT_RETENTION_MS, create, group, idempotent_call,
    new_call, ts,
};

fn call() -> NewCall {
    new_call(&create(), ts(1_000))
}

fn with_record(change: impl FnOnce(&mut CallRecordInit)) -> NewCall {
    let mut call = call();
    change(&mut call.record);
    call
}

fn with_policy(change: impl FnOnce(&mut PolicySnapshot)) -> NewCall {
    with_record(|record| change(record.policy.as_mut().unwrap()))
}

fn rejection(call: &NewCall) -> CallSnapshotError {
    CallSnapshot::parse(call).unwrap_err()
}

fn unsupported(call: &NewCall, feature: UnsupportedFeature) -> CallSnapshotError {
    CallSnapshotError::Unsupported {
        call_id: call.call_id,
        feature,
    }
}

#[test]
fn a_unicast_at_most_once_call_parses_into_what_the_backend_delivers() {
    let call = call();

    assert_eq!(
        CallSnapshot::parse(&call).unwrap(),
        CallSnapshot {
            revision: RevisionNumber::try_from(3).unwrap(),
            exchange_pattern: ExchangePattern::RequestResponse,
            dispatch: Dispatch::Unicast,
            idempotency_key: None,
            attempt_timeout: None,
            progress_interval: None,
            stop_grace: None,
            result_retention: Duration::from_millis(RESULT_RETENTION_MS),
            quotas: Vec::new(),
            pinned_group: None,
            dedup: None,
            group_limits: ostrel_backend::types::GroupLimits::default(),
        }
    );
}

#[test]
fn the_result_retention_is_carried_and_zero_keeps_no_result() {
    let fifteen_minutes = with_policy(|policy| policy.result_retention_ms = 900_000);
    let none = with_policy(|policy| policy.result_retention_ms = 0);

    assert_eq!(
        CallSnapshot::parse(&fifteen_minutes)
            .unwrap()
            .result_retention,
        Duration::from_mins(15)
    );
    assert_eq!(
        CallSnapshot::parse(&none).unwrap().result_retention,
        Duration::ZERO
    );
}

#[test]
fn a_stop_grace_is_carried_and_zero_means_none() {
    let with_grace = with_record(|record| record.stop_grace_ms = 5_000);
    let without = with_record(|record| record.stop_grace_ms = 0);

    assert_eq!(
        CallSnapshot::parse(&with_grace).unwrap().stop_grace,
        Some(Duration::from_secs(5))
    );
    assert_eq!(CallSnapshot::parse(&without).unwrap().stop_grace, None);
}

#[test]
fn an_idempotency_key_and_attempt_timers_are_carried() {
    let mut call = with_policy(|policy| {
        policy.attempt_timeout_ms = Some(20);
        policy.progress_interval_ms = Some(10);
    });
    call.record.idempotency_key = "order-42".to_owned();

    let snapshot = CallSnapshot::parse(&call).unwrap();

    assert_eq!(snapshot.idempotency_key, Some("order-42".to_owned()));
    assert_eq!(snapshot.attempt_timeout, Some(Duration::from_millis(20)));
    assert_eq!(snapshot.progress_interval, Some(Duration::from_millis(10)));
}

#[test]
fn every_streaming_exchange_pattern_is_carried() {
    for pattern in [
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ] {
        let call = with_record(|record| record.exchange_pattern = pattern.into());

        assert_eq!(
            CallSnapshot::parse(&call).unwrap().exchange_pattern,
            pattern
        );
    }
}

#[test]
fn a_record_naming_another_call_is_rejected_naming_both() {
    let other = CallId::generate();
    let call = with_record(|record| record.call_id = other.to_string());

    let error = rejection(&call);

    assert_eq!(
        error,
        CallSnapshotError::OtherCall {
            call_id: call.call_id,
            named: other.to_string(),
        }
    );
    assert_eq!(
        error.to_string(),
        format!("the record of call {} names call \"{other}\"", call.call_id)
    );
}

#[test]
fn a_record_naming_another_op_is_rejected_naming_both() {
    let call = with_record(|record| record.op_id = "acme.orders.v1.Orders/Ship".to_owned());

    let error = rejection(&call);

    assert_eq!(
        error.to_string(),
        format!(
            "the record of call {} names op \"acme.orders.v1.Orders/Ship\", not acme.orders.v1.Orders/Create",
            call.call_id
        )
    );
}

#[test]
fn a_record_of_revision_0_is_rejected() {
    let call = with_record(|record| record.revision = 0);

    assert_eq!(
        rejection(&call).to_string(),
        format!("the record of call {} names revision 0", call.call_id)
    );
}

#[test]
fn a_record_without_a_known_exchange_pattern_is_rejected_naming_the_value() {
    for value in [0, 9] {
        let call = with_record(|record| record.exchange_pattern = value);

        assert_eq!(
            rejection(&call).to_string(),
            format!(
                "the record of call {} has no known exchange pattern: {value}",
                call.call_id
            )
        );
    }
}

#[test]
fn a_record_without_a_policy_snapshot_is_rejected() {
    let call = with_record(|record| record.policy = None);

    assert_eq!(
        rejection(&call).to_string(),
        format!("the record of call {} has no policy snapshot", call.call_id)
    );
}

#[test]
fn a_policy_snapshot_without_a_known_dispatch_is_rejected_naming_the_value() {
    for value in [0, 7] {
        let call = with_policy(|policy| policy.dispatch = value);

        assert_eq!(
            rejection(&call).to_string(),
            format!(
                "the policy snapshot of call {} has no known dispatch: {value}",
                call.call_id
            )
        );
    }
}

#[test]
fn zero_attempt_timers_are_rejected() {
    let no_attempt_time = with_policy(|policy| policy.attempt_timeout_ms = Some(0));
    let no_progress_time = with_policy(|policy| policy.progress_interval_ms = Some(0));

    assert_eq!(
        rejection(&no_attempt_time).to_string(),
        format!(
            "the policy snapshot of call {} has a zero attempt timeout",
            no_attempt_time.call_id
        )
    );
    assert_eq!(
        rejection(&no_progress_time).to_string(),
        format!(
            "the policy snapshot of call {} has a zero progress interval",
            no_progress_time.call_id
        )
    );
}

#[test]
fn a_broadcast_call_parses_with_its_dispatch() {
    let call = with_policy(|policy| policy.dispatch = Dispatch::Broadcast.into());

    assert_eq!(
        CallSnapshot::parse(&call).unwrap().dispatch,
        Dispatch::Broadcast
    );
}

#[test]
fn a_call_with_a_dedup_spec_parses_with_the_terms_of_its_policy() {
    let call = idempotent_call(&create(), ts(1_000), 1);

    assert_eq!(
        CallSnapshot::parse(&call).unwrap().dedup,
        Some(DedupTerms {
            window: Duration::from_millis(DEDUP_WINDOW_MS),
            max_cached_result_bytes: MAX_CACHED_RESULT_BYTES,
        })
    );
}

#[test]
fn a_call_with_quotas_is_parsed_with_their_terms() {
    let call = NewCall {
        quotas: vec![QuotaCheck::Concurrency {
            name: "per-client".to_owned(),
            key_hash: [4; 32],
            max_in_flight: 2,
        }],
        ..call()
    };

    assert_eq!(CallSnapshot::parse(&call).unwrap().quotas.len(), 1);
}

#[test]
fn a_call_with_group_in_flight_limits_carries_them() {
    let call = with_policy(|policy| {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: Some(2),
            per_group: HashMap::from([("blue".to_owned(), 1)]),
        });
    });

    let limits = CallSnapshot::parse(&call).unwrap().group_limits;

    assert_eq!(
        (
            limits.limit_of(&group("blue")).map(NonZeroU32::get),
            limits.limit_of(&group("green")).map(NonZeroU32::get)
        ),
        (Some(1), Some(2))
    );
}

#[test]
fn a_group_limit_of_zero_is_invalid() {
    let call = with_policy(|policy| {
        policy.group_max_in_flight = Some(GroupLimits {
            default_limit: None,
            per_group: HashMap::from([("blue".to_owned(), 0)]),
        });
    });

    let error = rejection(&call);

    assert!(
        matches!(&error, CallSnapshotError::GroupLimits { .. }),
        "{error:?}"
    );
    assert!(matches!(
        BackendError::from(AdmitCallError::Snapshot(error)),
        BackendError::Invalid { .. }
    ));
}

#[test]
fn group_limits_without_any_limit_are_unlimited() {
    let call = with_policy(|policy| policy.group_max_in_flight = Some(GroupLimits::default()));

    assert_eq!(
        CallSnapshot::parse(&call).unwrap(),
        CallSnapshot::parse(&self::call()).unwrap()
    );
}

#[test]
fn an_unsupported_feature_says_which_call_needs_it() {
    let call = call();

    assert_eq!(
        unsupported(&call, UnsupportedFeature::Retries).to_string(),
        format!(
            "call {} needs retries and redelivery, which the Backend does not support yet",
            call.call_id
        )
    );
}

#[test]
fn a_contradicting_record_is_an_invalid_argument_with_its_message() {
    let call = with_record(|record| record.revision = 0);
    let error = rejection(&call);
    let message = error.to_string();

    let backend_error = BackendError::from(error);

    assert!(
        matches!(&backend_error, BackendError::Invalid { detail } if *detail == message),
        "{backend_error:?}"
    );
}

#[test]
fn an_unsupported_feature_is_an_internal_error_naming_it() {
    let call = call();

    let backend_error = BackendError::from(AdmitCallError::Snapshot(unsupported(
        &call,
        UnsupportedFeature::Broadcast,
    )));

    let BackendError::Internal { source } = &backend_error else {
        panic!("expected an internal error, got {backend_error:?}");
    };
    assert_eq!(
        source.downcast_ref::<MemoryBackendError>(),
        Some(&MemoryBackendError::Unsupported {
            feature: UnsupportedFeature::Broadcast
        })
    );
}
