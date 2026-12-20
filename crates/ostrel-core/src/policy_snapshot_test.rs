use std::collections::{BTreeMap, HashMap};

use ostrel_config::{AuthzDefaults, ByteSize, CelExpression, ConfigDuration};
use ostrel_gateway_proto::ostrel::{
    Delivery, Dispatch, Jitter, JsonUnknownFields, Quota, RetryOn, collect, group_selection, quota,
};
use ostrel_proto::ostrel::internal::v1::policy_snapshot;
use ostrel_registry::op_policy::{
    IdempotencyKeySource, PolicyField, SourceLayer, Sourced, builtin_policy,
};

use super::*;

fn op_layer<T>(value: T) -> Sourced<T> {
    Sourced::new(value, SourceLayer::Op)
}

fn builtin_snapshot() -> PolicySnapshot {
    let authz = AuthzDefaults::default();
    PolicySnapshot {
        dispatch: Dispatch::Unicast.into(),
        delivery: Delivery::AtMostOnce.into(),
        timeout_ms: 30_000,
        attempt_timeout_ms: None,
        wait_for_responder_ms: 0,
        idempotency: None,
        retry: Some(policy_snapshot::Retry {
            max_attempts: 1,
            backoff: Some(policy_snapshot::Backoff {
                initial_ms: 200,
                multiplier: 2.0,
                max_ms: 10_000,
                jitter: Jitter::Full.into(),
            }),
            retry_on: Vec::new(),
            prefer_different_responder: true,
        }),
        max_redeliveries: 3,
        errors: Vec::new(),
        authz: Some(policy_snapshot::Authz {
            call: authz.default_call.as_str().to_owned(),
            serve: authz.default_serve.as_str().to_owned(),
            cancel: authz.default_cancel.as_str().to_owned(),
        }),
        expose: vec!["internal".to_owned()],
        group_selection: Some(policy_snapshot::GroupSelection {
            prefer_instance_labels: std::collections::HashMap::new(),
            prefer_instance_wait_ms: 0,
            mode: group_selection::Mode::Any.into(),
            preferred: Vec::new(),
            target: None,
        }),
        collect: Some(policy_snapshot::Collect {
            policy: collect::Policy::All.into(),
            quorum: 0,
        }),
        stream: None,
        progress_interval_ms: None,
        quotas: Vec::new(),
        max_request_bytes: 1024 * 1024,
        max_response_bytes: 1024 * 1024,
        group_max_in_flight: Some(policy_snapshot::GroupLimits {
            default_limit: None,
            per_group: HashMap::new(),
        }),
        result_retention_ms: 15 * 60 * 1000,
        encrypt_payloads: false,
        inspectable: false,
        log_payloads: false,
        json_unknown_fields: JsonUnknownFields::Reject.into(),
        forward_token: false,
    }
}

#[test]
fn the_builtin_policy_of_a_request_response_op_snapshots_every_field_without_stream_limits() {
    assert_eq!(
        policy_snapshot(&builtin_policy(), ExchangePattern::RequestResponse),
        Ok(builtin_snapshot())
    );
}

#[test]
fn a_streaming_op_snapshots_its_stream_limits() {
    let mut policy = builtin_policy();
    policy.stream.max_items = op_layer(Some(500));

    let snapshot = policy_snapshot(&policy, ExchangePattern::Channel);

    assert_eq!(
        snapshot.map(|snapshot| snapshot.stream),
        Ok(Some(policy_snapshot::Stream {
            window_items: 64,
            window_bytes: 1024 * 1024,
            max_item_bytes: 1024 * 1024,
            max_items: Some(500),
            idle_timeout_ms: 5 * 60 * 1000,
            validate_items: true,
        }))
    );
}

#[test]
fn every_streaming_exchange_pattern_snapshots_stream_limits() {
    let streaming = [
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ];

    let with_stream: Vec<bool> = streaming
        .iter()
        .map(|pattern| {
            policy_snapshot(&builtin_policy(), *pattern)
                .is_ok_and(|snapshot| snapshot.stream.is_some())
        })
        .collect();

    assert_eq!(with_stream, vec![true, true, true]);
}

#[test]
fn an_idempotent_op_snapshots_where_its_key_comes_from_with_the_window_scope_and_cache_limit() {
    let mut by_field = builtin_policy();
    by_field.idempotency.key_source =
        op_layer(Some(IdempotencyKeySource::Field("order.id".to_owned())));
    by_field.idempotency.window = op_layer(ConfigDuration::from_mins(10));
    by_field.idempotency.scope = op_layer(CelExpression::new("tenant"));
    by_field.idempotency.max_cached_result_bytes = op_layer(ByteSize::from_kib(4));
    let mut by_header = builtin_policy();
    by_header.idempotency.key_source = op_layer(Some(IdempotencyKeySource::Header));

    let snapshots = [by_field, by_header].map(|policy| {
        policy_snapshot(&policy, ExchangePattern::RequestResponse)
            .map(|snapshot| snapshot.idempotency)
    });

    assert_eq!(
        snapshots,
        [
            Ok(Some(policy_snapshot::Idempotency {
                source: Some(policy_snapshot::idempotency::Source::KeyField(
                    "order.id".to_owned()
                )),
                window_ms: 10 * 60 * 1000,
                scope: "tenant".to_owned(),
                max_cached_result_bytes: 4096,
            })),
            Ok(Some(policy_snapshot::Idempotency {
                source: Some(policy_snapshot::idempotency::Source::KeyHeader(true)),
                window_ms: 60 * 60 * 1000,
                scope: ostrel_auth::cel::DEFAULT_SCOPE_EXPRESSION.to_owned(),
                max_cached_result_bytes: 256 * 1024,
            })),
        ]
    );
}

#[test]
fn optional_fields_lists_and_group_limits_are_snapshotted_as_set() {
    let mut policy = builtin_policy();
    policy.dispatch = op_layer(Dispatch::Broadcast);
    policy.delivery = op_layer(Delivery::AtLeastOnce);
    policy.attempt_timeout = op_layer(Some(ConfigDuration::from_secs(4)));
    policy.wait_for_responder = op_layer(ConfigDuration::from_millis(1500));
    policy.retry.max_attempts = op_layer(3);
    policy.retry.retry_on = op_layer(vec![RetryOn::Unavailable, RetryOn::Overloaded]);
    policy.retry.prefer_different_responder = op_layer(false);
    policy.max_redeliveries = op_layer(1);
    policy.errors = op_layer(vec!["acme.orders.v1.OutOfStock".to_owned()]);
    policy.expose = op_layer(vec!["internal".to_owned(), "public".to_owned()]);
    policy.group_selection.mode = op_layer(group_selection::Mode::Targeted);
    policy.group_selection.preferred = op_layer(vec!["eu".parse().unwrap(), "us".parse().unwrap()]);
    policy.group_selection.target = op_layer(Some(CelExpression::new("'tenant-' + tenant")));
    policy.group_selection.prefer_instance_labels = op_layer(vec![
        ("tier".to_owned(), "gold".to_owned()),
        ("zone".to_owned(), "b".to_owned()),
    ]);
    policy.group_selection.prefer_instance_wait = op_layer(ConfigDuration::from_millis(2500));
    policy.collect.policy = op_layer(collect::Policy::Quorum);
    policy.collect.quorum = op_layer(Some(2));
    policy.progress_interval = op_layer(Some(ConfigDuration::from_secs(20)));
    policy.group_max_in_flight.default_limit = op_layer(Some(8));
    policy.group_max_in_flight.per_group = BTreeMap::from([(
        "eu".parse().unwrap(),
        Sourced::new(2, SourceLayer::GroupOverride),
    )]);
    policy.encrypt_payloads = op_layer(true);
    policy.inspectable = op_layer(true);
    policy.log_payloads = op_layer(true);
    policy.json_unknown_fields = op_layer(JsonUnknownFields::Ignore);
    policy.forward_token = op_layer(true);

    let snapshot = policy_snapshot(&policy, ExchangePattern::RequestResponse);

    assert_eq!(
        snapshot,
        Ok(PolicySnapshot {
            dispatch: Dispatch::Broadcast.into(),
            delivery: Delivery::AtLeastOnce.into(),
            attempt_timeout_ms: Some(4000),
            wait_for_responder_ms: 1500,
            retry: Some(policy_snapshot::Retry {
                max_attempts: 3,
                retry_on: vec![RetryOn::Unavailable.into(), RetryOn::Overloaded.into()],
                prefer_different_responder: false,
                ..builtin_snapshot().retry.unwrap()
            }),
            max_redeliveries: 1,
            errors: vec!["acme.orders.v1.OutOfStock".to_owned()],
            expose: vec!["internal".to_owned(), "public".to_owned()],
            group_selection: Some(policy_snapshot::GroupSelection {
                prefer_instance_labels: std::collections::HashMap::from([
                    ("tier".to_owned(), "gold".to_owned()),
                    ("zone".to_owned(), "b".to_owned()),
                ]),
                prefer_instance_wait_ms: 2500,
                mode: group_selection::Mode::Targeted.into(),
                preferred: vec!["eu".to_owned(), "us".to_owned()],
                target: Some("'tenant-' + tenant".to_owned()),
            }),
            collect: Some(policy_snapshot::Collect {
                policy: collect::Policy::Quorum.into(),
                quorum: 2,
            }),
            progress_interval_ms: Some(20_000),
            group_max_in_flight: Some(policy_snapshot::GroupLimits {
                default_limit: Some(8),
                per_group: HashMap::from([("eu".to_owned(), 2)]),
            }),
            encrypt_payloads: true,
            inspectable: true,
            log_payloads: true,
            json_unknown_fields: JsonUnknownFields::Ignore.into(),
            forward_token: true,
            ..builtin_snapshot()
        })
    );
}

#[test]
fn quotas_are_snapshotted_with_absent_limits_as_zero() {
    let mut policy = builtin_policy();
    policy.quotas = op_layer(vec![
        Quota {
            name: "per-tenant".to_owned(),
            kind: quota::Kind::Rate.into(),
            key: "tenant".to_owned(),
            rate_per_second: Some(12.5),
            burst: Some(20),
            max_in_flight: None,
            mode: quota::Mode::Local.into(),
        },
        Quota {
            name: "in-flight".to_owned(),
            kind: quota::Kind::Concurrency.into(),
            key: "client.id".to_owned(),
            rate_per_second: None,
            burst: None,
            max_in_flight: Some(4),
            mode: quota::Mode::Exact.into(),
        },
    ]);

    let snapshot = policy_snapshot(&policy, ExchangePattern::RequestResponse);

    assert_eq!(
        snapshot.map(|snapshot| snapshot.quotas),
        Ok(vec![
            policy_snapshot::Quota {
                name: "per-tenant".to_owned(),
                kind: quota::Kind::Rate.into(),
                key: "tenant".to_owned(),
                rate_per_second: 12.5,
                burst: 20,
                max_in_flight: 0,
                mode: quota::Mode::Local.into(),
            },
            policy_snapshot::Quota {
                name: "in-flight".to_owned(),
                kind: quota::Kind::Concurrency.into(),
                key: "client.id".to_owned(),
                rate_per_second: 0.0,
                burst: 0,
                max_in_flight: 4,
                mode: quota::Mode::Exact.into(),
            },
        ])
    );
}

#[test]
fn a_duration_beyond_whole_milliseconds_in_64_bits_is_unrepresentable_and_names_its_field() {
    let mut policy = builtin_policy();
    policy.result_retention = op_layer(ConfigDuration::MAX);

    assert_eq!(
        policy_snapshot(&policy, ExchangePattern::RequestResponse),
        Err(UnrepresentableDuration {
            field: PolicyField::ResultRetention,
            duration: ConfigDuration::MAX,
        })
    );
}

#[test]
fn the_largest_duration_in_whole_milliseconds_is_representable() {
    let mut policy = builtin_policy();
    policy.result_retention = op_layer(ConfigDuration::from_millis(u64::MAX));

    assert_eq!(
        policy_snapshot(&policy, ExchangePattern::RequestResponse)
            .map(|snapshot| snapshot.result_retention_ms),
        Ok(u64::MAX)
    );
}

#[test]
fn an_attempt_timeout_beyond_whole_milliseconds_in_64_bits_is_unrepresentable() {
    let mut policy = builtin_policy();
    policy.attempt_timeout = op_layer(Some(ConfigDuration::MAX));

    assert_eq!(
        policy_snapshot(&policy, ExchangePattern::RequestResponse),
        Err(UnrepresentableDuration {
            field: PolicyField::AttemptTimeout,
            duration: ConfigDuration::MAX,
        })
    );
}

#[test]
fn a_progress_interval_beyond_whole_milliseconds_in_64_bits_is_unrepresentable() {
    let mut policy = builtin_policy();
    policy.progress_interval = op_layer(Some(ConfigDuration::MAX));

    assert_eq!(
        policy_snapshot(&policy, ExchangePattern::RequestResponse),
        Err(UnrepresentableDuration {
            field: PolicyField::ProgressInterval,
            duration: ConfigDuration::MAX,
        })
    );
}
