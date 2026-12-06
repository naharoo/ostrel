use ostrel_config::{CelExpression, ConfigDuration, QuotaConfig, QuotaKind, QuotaMode};
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::{Delivery, Dispatch, Quota, quota};
use ostrel_registry::op_policy::{
    EffectiveOpPolicy, IdempotencyKeySource, SourceLayer, Sourced, builtin_policy,
};

use super::*;
use crate::test_support::op;

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn op_layer<T>(value: T) -> Sourced<T> {
    Sourced::new(value, SourceLayer::Op)
}

fn check(
    policy: &EffectiveOpPolicy,
    exchange_pattern: ExchangePattern,
) -> Result<(), UnsupportedFeature> {
    check_supported_semantics(&op(CREATE), policy, exchange_pattern, &[])
}

fn cluster_quota(ops: &str) -> QuotaConfig {
    QuotaConfig {
        name: "per-tenant".to_owned(),
        ops: vec![ops.parse().unwrap()],
        kind: QuotaKind::Rate,
        key: CelExpression::new("tenant"),
        rate_per_second: Some(10.0),
        burst: Some(10),
        max_in_flight: None,
        mode: QuotaMode::default(),
    }
}

#[test]
fn an_at_most_once_unicast_request_response_without_waiting_or_retries_is_supported() {
    assert_eq!(
        check(&builtin_policy(), ExchangePattern::RequestResponse),
        Ok(())
    );
}

#[test]
fn streaming_exchange_patterns_are_not_supported_yet() {
    let checked = [
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ]
    .map(|pattern| check(&builtin_policy(), pattern));

    assert_eq!(
        checked,
        [
            Err(UnsupportedFeature::ExchangePattern(
                ExchangePattern::RequestStream
            )),
            Err(UnsupportedFeature::ExchangePattern(
                ExchangePattern::StreamRequest
            )),
            Err(UnsupportedFeature::ExchangePattern(
                ExchangePattern::Channel
            )),
        ]
    );
}

#[test]
fn each_policy_feature_beyond_the_core_loop_is_not_supported_yet() {
    let with = |change: fn(&mut EffectiveOpPolicy)| {
        let mut policy = builtin_policy();
        change(&mut policy);
        check(&policy, ExchangePattern::RequestResponse)
    };

    let checked = [
        with(|policy| policy.dispatch = op_layer(Dispatch::Broadcast)),
        with(|policy| policy.progress_interval = op_layer(Some(ConfigDuration::from_secs(5)))),
        with(|policy| {
            policy.quotas = op_layer(vec![Quota {
                name: "per-client".to_owned(),
                kind: quota::Kind::Concurrency.into(),
                key: "client.id".to_owned(),
                max_in_flight: Some(2),
                mode: quota::Mode::Exact.into(),
                ..Quota::default()
            }]);
        }),
        with(|policy| policy.encrypt_payloads = op_layer(true)),
    ];

    assert_eq!(
        checked,
        [
            Err(UnsupportedFeature::BroadcastDispatch),
            Err(UnsupportedFeature::ProgressRequirement),
            Err(UnsupportedFeature::Quotas),
            Err(UnsupportedFeature::PayloadEncryption),
        ]
    );
}

#[test]
fn an_op_that_waits_for_a_responder_is_supported() {
    let mut policy = builtin_policy();
    policy.wait_for_responder = op_layer(ConfigDuration::from_millis(1));

    assert_eq!(check(&policy, ExchangePattern::RequestResponse), Ok(()));
}

#[test]
fn a_cluster_quota_matching_the_op_is_not_supported_yet() {
    assert_eq!(
        check_supported_semantics(
            &op(CREATE),
            &builtin_policy(),
            ExchangePattern::RequestResponse,
            &[
                cluster_quota("acme.billing.*"),
                cluster_quota("acme.orders.*")
            ],
        ),
        Err(UnsupportedFeature::Quotas)
    );
}

#[test]
fn a_cluster_quota_of_other_ops_does_not_apply() {
    assert_eq!(
        check_supported_semantics(
            &op(CREATE),
            &builtin_policy(),
            ExchangePattern::RequestResponse,
            &[cluster_quota("acme.billing.*")],
        ),
        Ok(())
    );
}

#[test]
fn the_exchange_pattern_is_checked_before_the_policy() {
    let mut policy = builtin_policy();
    policy.dispatch = op_layer(Dispatch::Broadcast);

    assert_eq!(
        check(&policy, ExchangePattern::Channel),
        Err(UnsupportedFeature::ExchangePattern(
            ExchangePattern::Channel
        ))
    );
}

#[test]
fn each_unsupported_feature_is_named_for_the_caller() {
    let names = [
        UnsupportedFeature::ExchangePattern(ExchangePattern::Channel),
        UnsupportedFeature::BroadcastDispatch,
        UnsupportedFeature::ProgressRequirement,
        UnsupportedFeature::Quotas,
        UnsupportedFeature::PayloadEncryption,
    ]
    .map(|feature| feature.to_string());

    assert_eq!(
        names,
        [
            "the CHANNEL exchange pattern is not supported yet",
            "BROADCAST dispatch is not supported yet",
            "progress requirements are not supported yet",
            "quotas are not supported yet",
            "payload encryption is not supported yet",
        ]
        .map(str::to_owned)
    );
}

#[test]
fn an_op_with_an_idempotency_key_from_a_field_or_from_the_header_is_supported() {
    let with = |source: IdempotencyKeySource| {
        let mut policy = builtin_policy();
        policy.idempotency.key_source = op_layer(Some(source));
        check(&policy, ExchangePattern::RequestResponse)
    };

    assert_eq!(
        [
            with(IdempotencyKeySource::Header),
            with(IdempotencyKeySource::Field("order_id".to_owned())),
        ],
        [Ok(()), Ok(())]
    );
}

#[test]
fn an_at_least_once_op_is_supported() {
    let mut policy = builtin_policy();
    policy.delivery = op_layer(Delivery::AtLeastOnce);

    assert_eq!(check(&policy, ExchangePattern::RequestResponse), Ok(()));
}

#[test]
fn an_op_that_allows_retries_is_supported() {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = op_layer(3);

    assert_eq!(check(&policy, ExchangePattern::RequestResponse), Ok(()));
}

#[test]
fn an_op_with_quotas_of_its_own_or_of_the_cluster_is_supported() {
    let mut policy = builtin_policy();
    policy.quotas = op_layer(vec![Quota {
        name: "per-client".to_owned(),
        kind: quota::Kind::Concurrency.into(),
        key: "client.id".to_owned(),
        max_in_flight: Some(2),
        mode: quota::Mode::Local.into(),
        ..Quota::default()
    }]);

    assert_eq!(
        check_supported_semantics(&op(CREATE), &policy, ExchangePattern::RequestResponse),
        Ok(())
    );
}
