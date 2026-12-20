use std::collections::BTreeMap;

use ostrel_config::{ByteSize, CelExpression, ConfigDuration};
use ostrel_gateway_proto::ostrel::Quota;
use ostrel_gateway_proto::ostrel::collect::Policy as CollectPolicy;
use ostrel_gateway_proto::ostrel::group_selection::Mode as GroupSelectionMode;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch, Jitter, JsonUnknownFields, RetryOn};

use super::*;
use crate::op_policy::builtin_policy;
use crate::op_policy::layer::PolicyLayer;

fn group(name: &str) -> GroupName {
    name.parse().expect("test group name is valid")
}

fn layer_setting_every_field(source: SourceLayer) -> PolicyLayer {
    PolicyLayer {
        source,
        dispatch: Some(Dispatch::Broadcast),
        delivery: Some(Delivery::AtLeastOnce),
        timeout: Some(ConfigDuration::from_mins(1)),
        attempt_timeout: Some(ConfigDuration::from_secs(20)),
        wait_for_responder: Some(ConfigDuration::from_secs(5)),
        idempotency_key_source: Some(IdempotencyKeySource::Header),
        idempotency_window: Some(ConfigDuration::from_hours(2)),
        idempotency_scope: Some(CelExpression::new("tenant")),
        idempotency_max_cached_result_bytes: Some(ByteSize::from_kib(8)),
        retry_max_attempts: Some(3),
        retry_backoff_initial: Some(ConfigDuration::from_millis(100)),
        retry_backoff_multiplier: Some(1.5),
        retry_backoff_max: Some(ConfigDuration::from_secs(5)),
        retry_backoff_jitter: Some(Jitter::Equal),
        retry_on: vec![RetryOn::Overloaded],
        retry_prefer_different_responder: Some(false),
        max_redeliveries: Some(5),
        errors: vec!["OrderAlreadyExists".to_owned()],
        authz_call: Some(CelExpression::new("true")),
        authz_serve: Some(CelExpression::new("true")),
        authz_cancel: Some(CelExpression::new("true")),
        expose: vec!["public".to_owned()],
        group_selection_mode: Some(GroupSelectionMode::Preferred),
        group_selection_preferred: vec![group("eu-west")],
        group_selection_target: Some(CelExpression::new("tenant")),
        group_selection_prefer_labels: vec![("zone".to_owned(), "b".to_owned())],
        group_selection_prefer_wait: Some(ConfigDuration::from_secs(7)),
        collect_policy: Some(CollectPolicy::Quorum),
        collect_quorum: Some(2),
        stream_window_items: Some(8),
        stream_window_bytes: Some(ByteSize::from_kib(4)),
        stream_max_item_bytes: Some(ByteSize::from_kib(1)),
        stream_max_items: Some(100),
        stream_idle_timeout: Some(ConfigDuration::from_secs(30)),
        stream_validate_items: Some(false),
        progress_interval: Some(ConfigDuration::from_secs(10)),
        quotas: vec![Quota::default()],
        max_request_bytes: Some(ByteSize::from_kib(2)),
        max_response_bytes: Some(ByteSize::from_kib(4)),
        group_max_in_flight: Some(50),
        result_retention: Some(ConfigDuration::from_hours(1)),
        encrypt_payloads: Some(true),
        inspectable: Some(true),
        log_payloads: Some(true),
        json_unknown_fields: Some(JsonUnknownFields::Ignore),
        forward_token: Some(true),
    }
}

#[test]
fn overlaying_an_empty_layer_changes_nothing() {
    let mut policy = builtin_policy();

    policy.overlay(PolicyLayer::empty(SourceLayer::Op));

    assert_eq!(policy, builtin_policy());
}

#[test]
fn a_layer_setting_every_field_becomes_the_source_of_every_field() {
    let mut policy = builtin_policy();

    policy.overlay(layer_setting_every_field(SourceLayer::Op));

    for (field, source) in policy.field_sources() {
        assert_eq!(source, SourceLayer::Op, "source of {field}");
    }
}

#[test]
fn every_set_field_replaces_its_value() {
    let mut policy = builtin_policy();

    policy.overlay(layer_setting_every_field(SourceLayer::Service));

    let service = |value| Sourced::new(value, SourceLayer::Service);
    assert_eq!(policy.dispatch, service(Dispatch::Broadcast));
    assert_eq!(
        policy.attempt_timeout,
        Sourced::new(Some(ConfigDuration::from_secs(20)), SourceLayer::Service)
    );
    assert_eq!(
        policy.idempotency.key_source,
        Sourced::new(Some(IdempotencyKeySource::Header), SourceLayer::Service)
    );
    assert_eq!(
        policy.retry.retry_on,
        Sourced::new(vec![RetryOn::Overloaded], SourceLayer::Service)
    );
    assert_eq!(
        policy.group_selection.preferred,
        Sourced::new(vec![group("eu-west")], SourceLayer::Service)
    );
    assert_eq!(
        policy.group_selection.prefer_instance_labels,
        Sourced::new(
            vec![("zone".to_owned(), "b".to_owned())],
            SourceLayer::Service
        )
    );
    assert_eq!(
        policy.group_selection.prefer_instance_wait,
        Sourced::new(ConfigDuration::from_secs(7), SourceLayer::Service)
    );
    assert_eq!(
        policy.group_max_in_flight.default_limit,
        Sourced::new(Some(50), SourceLayer::Service)
    );
    assert_eq!(
        policy.forward_token,
        Sourced::new(true, SourceLayer::Service)
    );
}

#[test]
fn a_later_layer_wins_over_an_earlier_one() {
    let mut policy = builtin_policy();
    let mut op = PolicyLayer::empty(SourceLayer::Op);
    op.timeout = Some(ConfigDuration::from_mins(3));

    policy.overlay(layer_setting_every_field(SourceLayer::Service));
    policy.overlay(op);

    assert_eq!(
        policy.timeout,
        Sourced::new(ConfigDuration::from_mins(3), SourceLayer::Op)
    );
    assert_eq!(policy.delivery.source, SourceLayer::Service);
}

#[test]
fn an_empty_list_inherits_and_a_non_empty_list_replaces_the_whole_list() {
    let mut policy = builtin_policy();
    let mut service = PolicyLayer::empty(SourceLayer::Service);
    service.expose = vec!["public".to_owned(), "partner".to_owned()];
    let mut op = PolicyLayer::empty(SourceLayer::Op);
    op.errors = vec!["NotFound".to_owned()];

    policy.overlay(service);
    policy.overlay(op);

    assert_eq!(
        policy.expose,
        Sourced::new(
            vec!["public".to_owned(), "partner".to_owned()],
            SourceLayer::Service
        )
    );
    assert_eq!(
        policy.errors,
        Sourced::new(vec!["NotFound".to_owned()], SourceLayer::Op)
    );
}

#[test]
fn overlay_never_touches_per_group_limits() {
    let mut policy = builtin_policy();
    policy.group_max_in_flight.per_group.insert(
        group("billing"),
        Sourced::new(4, SourceLayer::GroupOverride),
    );

    policy.overlay(layer_setting_every_field(SourceLayer::Op));

    assert_eq!(
        policy.group_max_in_flight.per_group,
        BTreeMap::from([(
            group("billing"),
            Sourced::new(4, SourceLayer::GroupOverride)
        )])
    );
}

#[test]
fn field_sources_list_every_field_once_in_options_order() {
    let fields: Vec<PolicyField> = builtin_policy()
        .field_sources()
        .into_iter()
        .map(|(field, _)| field)
        .collect();

    assert_eq!(fields, PolicyField::ALL);
}

#[test]
fn group_max_in_flight_source_is_the_source_of_the_default_limit() {
    let mut policy = builtin_policy();
    policy.group_max_in_flight.default_limit = Sourced::new(Some(9), SourceLayer::Cluster);
    policy.group_max_in_flight.per_group.insert(
        group("billing"),
        Sourced::new(4, SourceLayer::GroupOverride),
    );

    let source = policy
        .field_sources()
        .into_iter()
        .find_map(|(field, source)| (field == PolicyField::GroupMaxInFlight).then_some(source));

    assert_eq!(source, Some(SourceLayer::Cluster));
}

fn with_max_attempts(source: SourceLayer) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = Sourced::new(3, source);
    policy
}

#[test]
fn a_stream_ignores_the_retry_attempts_the_cluster_or_the_service_set() {
    for source in [SourceLayer::Cluster, SourceLayer::Service] {
        let streaming = with_max_attempts(source).for_a_stream();

        assert_eq!(
            (
                streaming.retry.max_attempts.value,
                streaming.retry.max_attempts.source
            ),
            (1, SourceLayer::Builtin),
            "{source:?}"
        );
    }
}

#[test]
fn a_stream_keeps_the_retry_attempts_its_own_op_sets_so_that_the_rule_can_refuse_them() {
    let streaming = with_max_attempts(SourceLayer::Op).for_a_stream();

    assert_eq!(
        (
            streaming.retry.max_attempts.value,
            streaming.retry.max_attempts.source
        ),
        (3, SourceLayer::Op)
    );
}

#[test]
fn a_stream_changes_nothing_else_and_nothing_when_the_attempts_are_the_builtin_one() {
    let builtin = builtin_policy();

    assert_eq!(builtin.clone().for_a_stream(), builtin);
}

#[test]
fn a_higher_layers_instance_labels_replace_the_lower_ones_whole_and_the_wait_is_its_own_field() {
    let mut policy = builtin_policy();
    policy.overlay(PolicyLayer {
        group_selection_prefer_labels: vec![
            ("tier".to_owned(), "gold".to_owned()),
            ("zone".to_owned(), "a".to_owned()),
        ],
        group_selection_prefer_wait: Some(ConfigDuration::from_secs(9)),
        ..PolicyLayer::empty(SourceLayer::Service)
    });

    policy.overlay(PolicyLayer {
        group_selection_prefer_labels: vec![("zone".to_owned(), "b".to_owned())],
        ..PolicyLayer::empty(SourceLayer::Op)
    });

    assert_eq!(
        policy.group_selection.prefer_instance_labels,
        Sourced::new(vec![("zone".to_owned(), "b".to_owned())], SourceLayer::Op),
        "the op's labels replace the service's, tier included"
    );
    assert_eq!(
        policy.group_selection.prefer_instance_wait,
        Sourced::new(ConfigDuration::from_secs(9), SourceLayer::Service),
        "the wait the op did not set stays the service's"
    );
}
