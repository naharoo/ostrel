use std::collections::BTreeMap;

use ostrel_config::{
    AuthzDefaults, BackoffDefaults, CapsConfig, CelExpression, ClusterConfig, ConfigDuration,
    GroupOverride, OpPolicyDefaults, RetryDefaults,
};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_gateway_proto::ostrel as proto;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch, Jitter, RetryOn};

use super::*;
use crate::op_policy::{
    Cap, CapViolation, ClusterPolicyProblem, ExceedingValue, IdempotencyKeySource, LimitValue,
    PolicyField,
};

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn op(text: &str) -> OpId {
    text.parse().expect("test OpId is valid")
}

fn group(name: &str) -> GroupName {
    name.parse().expect("test group name is valid")
}

fn cluster(defaults: &OpPolicyDefaults) -> ClusterPolicy {
    ClusterPolicy::new(
        defaults,
        &AuthzDefaults::default(),
        &[],
        &CapsConfig::default(),
    )
    .expect("cluster policy is valid")
}

fn with_overrides(overrides: &[GroupOverride]) -> ClusterPolicy {
    ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        overrides,
        &CapsConfig::default(),
    )
    .expect("cluster policy is valid")
}

fn group_override(ops: &[&str], group: &str, limit: u32) -> GroupOverride {
    GroupOverride {
        ops: ops
            .iter()
            .map(|glob| glob.parse().expect("test op glob is valid"))
            .collect(),
        group: group.parse().expect("test group name is valid"),
        group_max_in_flight: limit,
    }
}

fn resolve(
    cluster: &ClusterPolicy,
    service: Option<&proto::OpOptions>,
    op_options: Option<&proto::OpOptions>,
) -> EffectiveOpPolicy {
    cluster
        .resolve(&op(CREATE), service, op_options)
        .expect("options are valid")
}

fn timeout_options(timeout: &str) -> proto::OpOptions {
    proto::OpOptions {
        timeout: Some(timeout.to_owned()),
        ..proto::OpOptions::default()
    }
}

#[test]
fn op_without_any_layer_gets_the_builtin_policy() {
    let policy = resolve(&cluster(&OpPolicyDefaults::default()), None, None);

    assert_eq!(policy, builtin_policy());
}

#[test]
fn empty_options_change_nothing() {
    let empty = proto::OpOptions::default();

    let policy = resolve(
        &cluster(&OpPolicyDefaults::default()),
        Some(&empty),
        Some(&empty),
    );

    assert_eq!(policy, builtin_policy());
}

#[test]
fn cluster_default_overrides_the_builtin_value() {
    let defaults = OpPolicyDefaults {
        timeout: Some(ConfigDuration::from_mins(1)),
        ..OpPolicyDefaults::default()
    };

    let policy = resolve(&cluster(&defaults), None, None);

    assert_eq!(
        policy.timeout,
        Sourced::new(ConfigDuration::from_mins(1), SourceLayer::Cluster)
    );
    assert_eq!(policy.delivery.source, SourceLayer::Builtin);
}

#[test]
fn service_defaults_override_the_cluster_and_op_options_override_the_service() {
    let defaults = OpPolicyDefaults {
        timeout: Some(ConfigDuration::from_mins(1)),
        ..OpPolicyDefaults::default()
    };

    let from_service = resolve(&cluster(&defaults), Some(&timeout_options("2m")), None);
    let from_op = resolve(
        &cluster(&defaults),
        Some(&timeout_options("2m")),
        Some(&timeout_options("3m")),
    );

    assert_eq!(
        from_service.timeout,
        Sourced::new(ConfigDuration::from_mins(2), SourceLayer::Service)
    );
    assert_eq!(
        from_op.timeout,
        Sourced::new(ConfigDuration::from_mins(3), SourceLayer::Op)
    );
}

#[test]
fn absent_op_field_inherits_the_service_value() {
    let service = proto::OpOptions {
        delivery: Delivery::AtLeastOnce.into(),
        ..proto::OpOptions::default()
    };

    let policy = resolve(
        &cluster(&OpPolicyDefaults::default()),
        Some(&service),
        Some(&timeout_options("3m")),
    );

    assert_eq!(
        policy.delivery,
        Sourced::new(Delivery::AtLeastOnce, SourceLayer::Service)
    );
    assert_eq!(policy.timeout.source, SourceLayer::Op);
}

#[test]
fn unspecified_enum_in_a_higher_layer_keeps_the_lower_value() {
    let service = proto::OpOptions {
        dispatch: Dispatch::Broadcast.into(),
        ..proto::OpOptions::default()
    };
    let op_options = proto::OpOptions {
        dispatch: Dispatch::Unspecified.into(),
        ..proto::OpOptions::default()
    };

    let policy = resolve(
        &cluster(&OpPolicyDefaults::default()),
        Some(&service),
        Some(&op_options),
    );

    assert_eq!(
        policy.dispatch,
        Sourced::new(Dispatch::Broadcast, SourceLayer::Service)
    );
}

#[test]
fn present_false_and_zero_override_like_any_other_value() {
    let op_options = proto::OpOptions {
        max_redeliveries: Some(0),
        retry: Some(proto::Retry {
            prefer_different_responder: Some(false),
            ..proto::Retry::default()
        }),
        ..proto::OpOptions::default()
    };

    let policy = resolve(
        &cluster(&OpPolicyDefaults::default()),
        None,
        Some(&op_options),
    );

    assert_eq!(policy.max_redeliveries, Sourced::new(0, SourceLayer::Op));
    assert_eq!(
        policy.retry.prefer_different_responder,
        Sourced::new(false, SourceLayer::Op)
    );
}

#[test]
fn message_fields_merge_field_by_field_across_layers() {
    let defaults = OpPolicyDefaults {
        retry: RetryDefaults {
            backoff: BackoffDefaults {
                jitter: Some(Jitter::Equal),
                ..BackoffDefaults::default()
            },
            ..RetryDefaults::default()
        },
        ..OpPolicyDefaults::default()
    };
    let service = proto::OpOptions {
        retry: Some(proto::Retry {
            backoff: Some(proto::Backoff {
                initial: Some("1s".to_owned()),
                ..proto::Backoff::default()
            }),
            ..proto::Retry::default()
        }),
        ..proto::OpOptions::default()
    };
    let op_options = proto::OpOptions {
        retry: Some(proto::Retry {
            max_attempts: Some(3),
            ..proto::Retry::default()
        }),
        ..proto::OpOptions::default()
    };

    let retry = resolve(&cluster(&defaults), Some(&service), Some(&op_options)).retry;

    assert_eq!(retry.max_attempts, Sourced::new(3, SourceLayer::Op));
    assert_eq!(
        retry.backoff.initial,
        Sourced::new(ConfigDuration::from_secs(1), SourceLayer::Service)
    );
    assert_eq!(
        retry.backoff.jitter,
        Sourced::new(Jitter::Equal, SourceLayer::Cluster)
    );
    assert_eq!(
        retry.backoff.max,
        Sourced::new(ConfigDuration::from_secs(10), SourceLayer::Builtin)
    );
    assert_eq!(
        retry.prefer_different_responder.source,
        SourceLayer::Builtin
    );
}

#[test]
fn non_empty_repeated_field_replaces_the_whole_lower_list() {
    let defaults = OpPolicyDefaults {
        retry: RetryDefaults {
            retry_on: vec![RetryOn::NoResponders, RetryOn::Overloaded],
            ..RetryDefaults::default()
        },
        ..OpPolicyDefaults::default()
    };
    let op_options = proto::OpOptions {
        retry: Some(proto::Retry {
            retry_on: vec![RetryOn::Throttled.into()],
            ..proto::Retry::default()
        }),
        expose: vec!["public".to_owned()],
        ..proto::OpOptions::default()
    };

    let policy = resolve(&cluster(&defaults), None, Some(&op_options));

    assert_eq!(
        policy.retry.retry_on,
        Sourced::new(vec![RetryOn::Throttled], SourceLayer::Op)
    );
    assert_eq!(
        policy.expose,
        Sourced::new(vec!["public".to_owned()], SourceLayer::Op)
    );
}

#[test]
fn empty_repeated_field_inherits_the_lower_list() {
    let defaults = OpPolicyDefaults {
        expose: vec!["public".to_owned()],
        ..OpPolicyDefaults::default()
    };
    let op_options = proto::OpOptions {
        expose: Vec::new(),
        ..proto::OpOptions::default()
    };

    let policy = resolve(&cluster(&defaults), None, Some(&op_options));

    assert_eq!(
        policy.expose,
        Sourced::new(vec!["public".to_owned()], SourceLayer::Cluster)
    );
}

#[test]
fn per_op_only_fields_come_from_the_contract() {
    let service = proto::OpOptions {
        errors: vec!["OrderAlreadyExists".to_owned()],
        ..proto::OpOptions::default()
    };
    let op_options = proto::OpOptions {
        idempotency: Some(proto::Idempotency {
            source: Some(proto::idempotency::Source::KeyField("order_id".to_owned())),
            ..proto::Idempotency::default()
        }),
        authz: Some(proto::Authz {
            call: Some("true".to_owned()),
            ..proto::Authz::default()
        }),
        ..proto::OpOptions::default()
    };

    let policy = resolve(
        &cluster(&OpPolicyDefaults::default()),
        Some(&service),
        Some(&op_options),
    );

    assert_eq!(
        policy.errors,
        Sourced::new(vec!["OrderAlreadyExists".to_owned()], SourceLayer::Service)
    );
    assert_eq!(
        policy.idempotency.key_source,
        Sourced::new(
            Some(IdempotencyKeySource::Field("order_id".to_owned())),
            SourceLayer::Op
        )
    );
    assert_eq!(
        policy.authz.call,
        Sourced::new(CelExpression::new("true"), SourceLayer::Op)
    );
    assert_eq!(policy.authz.serve.source, SourceLayer::Builtin);
}

#[test]
fn optional_field_without_builtin_value_is_set_by_a_layer() {
    let op_options = proto::OpOptions {
        attempt_timeout: Some("5s".to_owned()),
        stream: Some(proto::StreamOptions {
            max_items: Some(10),
            ..proto::StreamOptions::default()
        }),
        ..proto::OpOptions::default()
    };

    let policy = resolve(
        &cluster(&OpPolicyDefaults::default()),
        None,
        Some(&op_options),
    );

    assert_eq!(
        policy.attempt_timeout,
        Sourced::new(Some(ConfigDuration::from_secs(5)), SourceLayer::Op)
    );
    assert_eq!(
        policy.stream.max_items,
        Sourced::new(Some(10), SourceLayer::Op)
    );
}

#[test]
fn cluster_authz_rules_resolve_with_the_cluster_source() {
    let authz = AuthzDefaults {
        default_serve: CelExpression::new("true"),
        ..AuthzDefaults::default()
    };
    let cluster = ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &authz,
        &[],
        &CapsConfig::default(),
    )
    .expect("cluster policy is valid");

    let policy = resolve(&cluster, None, None);

    assert_eq!(
        policy.authz.serve,
        Sourced::new(CelExpression::new("true"), SourceLayer::Cluster)
    );
    assert_eq!(policy.authz.call.source, SourceLayer::Builtin);
}

#[test]
fn field_sources_name_the_layer_of_every_field() {
    let defaults = OpPolicyDefaults {
        delivery: Some(Delivery::AtLeastOnce),
        ..OpPolicyDefaults::default()
    };

    let sources = resolve(&cluster(&defaults), Some(&timeout_options("1m")), None).field_sources();

    let fields: Vec<PolicyField> = sources.iter().map(|&(field, _)| field).collect();
    assert_eq!(fields, PolicyField::ALL);
    let source_of = |wanted| {
        sources
            .iter()
            .find_map(|&(field, source)| (field == wanted).then_some(source))
    };
    assert_eq!(source_of(PolicyField::Delivery), Some(SourceLayer::Cluster));
    assert_eq!(source_of(PolicyField::Timeout), Some(SourceLayer::Service));
    assert_eq!(source_of(PolicyField::Dispatch), Some(SourceLayer::Builtin));
}

#[test]
fn invalid_options_of_both_contract_layers_are_reported_together() {
    let invalid = cluster(&OpPolicyDefaults::default())
        .resolve(
            &op(CREATE),
            Some(&timeout_options("never")),
            Some(&proto::OpOptions {
                dispatch: 7,
                ..proto::OpOptions::default()
            }),
        )
        .expect_err("options are invalid");

    let located: Vec<(SourceLayer, PolicyField)> = invalid
        .problems()
        .iter()
        .map(|problem| (problem.layer, problem.field))
        .collect();
    assert_eq!(
        located,
        [
            (SourceLayer::Service, PolicyField::Timeout),
            (SourceLayer::Op, PolicyField::Dispatch),
        ]
    );
}

#[test]
fn invalid_options_of_one_contract_layer_are_reported_alone() {
    let invalid = cluster(&OpPolicyDefaults::default())
        .resolve(
            &op(CREATE),
            Some(&timeout_options("1s")),
            Some(&timeout_options("never")),
        )
        .expect_err("op options are invalid");

    let located: Vec<(SourceLayer, PolicyField)> = invalid
        .problems()
        .iter()
        .map(|problem| (problem.layer, problem.field))
        .collect();
    assert_eq!(located, [(SourceLayer::Op, PolicyField::Timeout)]);
}

#[test]
fn group_override_sets_the_limit_of_its_group_for_matching_ops() {
    let cluster = with_overrides(&[group_override(&["acme.orders.v1.*"], "billing", 40)]);

    let limits = resolve(&cluster, None, None).group_max_in_flight;

    assert_eq!(
        limits.per_group,
        BTreeMap::from([(
            group("billing"),
            Sourced::new(40, SourceLayer::GroupOverride)
        )])
    );
    assert_eq!(
        limits.default_limit,
        Sourced::new(None, SourceLayer::Builtin)
    );
}

#[test]
fn group_override_does_not_apply_to_other_ops() {
    let cluster = with_overrides(&[group_override(&["acme.billing.v1.*"], "billing", 40)]);

    let limits = resolve(&cluster, None, None).group_max_in_flight;

    assert_eq!(limits.per_group, BTreeMap::new());
}

#[test]
fn group_override_matches_when_any_of_its_globs_matches() {
    let cluster = with_overrides(&[group_override(
        &["acme.billing.v1.*", "acme.orders.v1.Orders/Create"],
        "billing",
        40,
    )]);

    let limits = resolve(&cluster, None, None).group_max_in_flight;

    assert_eq!(limits.per_group.len(), 1);
}

#[test]
fn group_override_changes_only_group_max_in_flight() {
    let cluster = with_overrides(&[group_override(&["*"], "billing", 40)]);

    let mut policy = resolve(&cluster, None, None);
    policy.group_max_in_flight.per_group.clear();

    assert_eq!(policy, builtin_policy());
}

#[test]
fn group_overrides_keep_the_contract_group_max_in_flight_as_the_default_limit() {
    let cluster = with_overrides(&[group_override(&["*"], "billing", 40)]);
    let op_options = proto::OpOptions {
        group_max_in_flight: Some(10),
        ..proto::OpOptions::default()
    };

    let limits = resolve(&cluster, None, Some(&op_options)).group_max_in_flight;

    assert_eq!(
        limits.default_limit,
        Sourced::new(Some(10), SourceLayer::Op)
    );
    assert_eq!(
        limits.per_group.get(&group("billing")),
        Some(&Sourced::new(40, SourceLayer::GroupOverride))
    );
}

#[test]
fn overrides_for_different_groups_each_apply() {
    let cluster = with_overrides(&[
        group_override(&["acme.*"], "billing", 40),
        group_override(&["acme.orders.*"], "shipping", 7),
    ]);

    let limits = resolve(&cluster, None, None).group_max_in_flight;

    assert_eq!(
        limits.per_group,
        BTreeMap::from([
            (
                group("billing"),
                Sourced::new(40, SourceLayer::GroupOverride)
            ),
            (
                group("shipping"),
                Sourced::new(7, SourceLayer::GroupOverride)
            ),
        ])
    );
}

#[test]
fn overlapping_overrides_for_one_group_resolve_to_the_lowest_limit() {
    let lower_last = with_overrides(&[
        group_override(&["acme.*"], "billing", 40),
        group_override(&["acme.orders.*"], "billing", 7),
    ]);
    let lower_first = with_overrides(&[
        group_override(&["acme.orders.*"], "billing", 7),
        group_override(&["acme.*"], "billing", 40),
    ]);

    for cluster in [lower_last, lower_first] {
        let limits = resolve(&cluster, None, None).group_max_in_flight;
        assert_eq!(
            limits.per_group.get(&group("billing")),
            Some(&Sourced::new(7, SourceLayer::GroupOverride))
        );
    }
}

#[test]
fn group_override_without_ops_is_rejected() {
    let error = ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        &[
            group_override(&["acme.*"], "shipping", 4),
            group_override(&[], "billing", 4),
        ],
        &CapsConfig::default(),
    )
    .expect_err("an override without ops is invalid");

    assert_eq!(
        error.problems(),
        [ClusterPolicyProblem::OverrideWithoutOps {
            index: 1,
            group: group("billing"),
        }]
    );
    assert_eq!(
        error.to_string(),
        "invalid cluster Op Policy: groups.overrides[1].ops is empty, so the override of group billing applies to no op"
    );
}

#[test]
fn group_override_without_ops_in_an_unvalidated_config_is_rejected() {
    let config = ClusterConfig::from_yaml(
        "\
cluster: { name: test }
backend: { kind: memory }
listeners: [{ name: internal, kind: grpc, bind: '0.0.0.0:7700' }]
groups:
  overrides:
    - ops: []
      group: billing
      group_max_in_flight: 40
",
    )
    .expect("config parses without structural validation");

    let error =
        ClusterPolicy::from_config(&config).expect_err("an override without ops is invalid");

    assert_eq!(
        error.problems(),
        [ClusterPolicyProblem::OverrideWithoutOps {
            index: 0,
            group: group("billing"),
        }]
    );
}

#[test]
fn overrides_without_ops_are_reported_with_the_cap_violations() {
    let caps = CapsConfig {
        max_group_max_in_flight: Some(50),
        ..CapsConfig::default()
    };
    let defaults = OpPolicyDefaults {
        timeout: Some(ConfigDuration::from_hours(5)),
        attempt_timeout: Some(ConfigDuration::from_mins(1)),
        group_max_in_flight: Some(50),
        ..OpPolicyDefaults::default()
    };

    let error = ClusterPolicy::new(
        &defaults,
        &AuthzDefaults::default(),
        &[group_override(&[], "shipping", 51)],
        &caps,
    )
    .expect_err("defaults and override are invalid");

    assert_eq!(
        error.problems(),
        [
            ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::Timeout,
                group: None,
                value: ExceedingValue::Set(LimitValue::Duration(ConfigDuration::from_hours(5))),
                cap: Cap::MaxTimeout,
                cap_value: LimitValue::Duration(ConfigDuration::from_hours(4)),
                source: SourceLayer::Cluster,
            }),
            ClusterPolicyProblem::OverrideWithoutOps {
                index: 0,
                group: group("shipping"),
            },
            ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::GroupMaxInFlight,
                group: Some(group("shipping")),
                value: ExceedingValue::Set(LimitValue::Count(51)),
                cap: Cap::MaxGroupMaxInFlight,
                cap_value: LimitValue::Count(50),
                source: SourceLayer::GroupOverride,
            }),
        ]
    );
}

#[test]
fn group_override_glob_matches_ops_case_sensitively() {
    let cluster = with_overrides(&[group_override(&["acme.orders.v1.orders/*"], "billing", 4)]);

    let limits = resolve(&cluster, None, None).group_max_in_flight;

    assert_eq!(limits.per_group, BTreeMap::new());
}

#[test]
fn group_override_glob_wildcard_matches_across_the_method_separator() {
    let cluster = with_overrides(&[group_override(&["acme.orders.*Create"], "billing", 4)]);

    let limits = resolve(&cluster, None, None).group_max_in_flight;

    assert_eq!(limits.per_group.len(), 1);
}

#[test]
fn cluster_default_exceeding_a_cap_is_rejected() {
    let defaults = OpPolicyDefaults {
        timeout: Some(ConfigDuration::from_hours(5)),
        attempt_timeout: Some(ConfigDuration::from_mins(1)),
        ..OpPolicyDefaults::default()
    };

    let error = ClusterPolicy::new(
        &defaults,
        &AuthzDefaults::default(),
        &[],
        &CapsConfig::default(),
    )
    .expect_err("default exceeds max_timeout");

    assert_eq!(
        error.problems(),
        [ClusterPolicyProblem::CapExceeded(CapViolation {
            field: PolicyField::Timeout,
            group: None,
            value: ExceedingValue::Set(LimitValue::Duration(ConfigDuration::from_hours(5))),
            cap: Cap::MaxTimeout,
            cap_value: LimitValue::Duration(ConfigDuration::from_hours(4)),
            source: SourceLayer::Cluster,
        })]
    );
}

#[test]
fn builtin_default_exceeding_a_lowered_cap_is_rejected() {
    let caps = CapsConfig {
        max_timeout: ConfigDuration::from_secs(10),
        ..CapsConfig::default()
    };

    let error = ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        &[],
        &caps,
    )
    .expect_err("builtin timeout exceeds max_timeout");

    assert_eq!(
        error.problems(),
        [
            ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::Timeout,
                group: None,
                value: ExceedingValue::Set(LimitValue::Duration(ConfigDuration::from_secs(30))),
                cap: Cap::MaxTimeout,
                cap_value: LimitValue::Duration(ConfigDuration::from_secs(10)),
                source: SourceLayer::Builtin,
            }),
            ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::AttemptTimeout,
                group: None,
                value: ExceedingValue::UnsetBoundedBy {
                    field: PolicyField::Timeout,
                    bound: LimitValue::Duration(ConfigDuration::from_secs(30)),
                },
                cap: Cap::MaxAttemptTimeout,
                cap_value: LimitValue::Duration(ConfigDuration::from_secs(10)),
                source: SourceLayer::Builtin,
            })
        ]
    );
}

#[test]
fn builtin_unset_attempt_timeout_bounded_by_a_timeout_above_a_lowered_cap_is_rejected() {
    let caps = CapsConfig {
        max_attempt_timeout: Some(ConfigDuration::from_secs(10)),
        ..CapsConfig::default()
    };

    let error = ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        &[],
        &caps,
    )
    .expect_err("builtin timeout bounds the unset attempt timeout above the cap");

    assert_eq!(
        error.problems(),
        [ClusterPolicyProblem::CapExceeded(CapViolation {
            field: PolicyField::AttemptTimeout,
            group: None,
            value: ExceedingValue::UnsetBoundedBy {
                field: PolicyField::Timeout,
                bound: LimitValue::Duration(ConfigDuration::from_secs(30)),
            },
            cap: Cap::MaxAttemptTimeout,
            cap_value: LimitValue::Duration(ConfigDuration::from_secs(10)),
            source: SourceLayer::Builtin,
        })]
    );
}

#[test]
fn builtin_unlimited_group_max_in_flight_is_rejected_once_the_cap_is_set() {
    let caps = CapsConfig {
        max_group_max_in_flight: Some(100),
        ..CapsConfig::default()
    };

    let error = ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        &[],
        &caps,
    )
    .expect_err("unlimited exceeds a set max_group_max_in_flight");

    assert_eq!(
        error.problems(),
        [ClusterPolicyProblem::CapExceeded(CapViolation {
            field: PolicyField::GroupMaxInFlight,
            group: None,
            value: ExceedingValue::Unlimited,
            cap: Cap::MaxGroupMaxInFlight,
            cap_value: LimitValue::Count(100),
            source: SourceLayer::Builtin,
        })]
    );
}

#[test]
fn cluster_default_lowered_below_a_lowered_cap_is_accepted() {
    let caps = CapsConfig {
        max_timeout: ConfigDuration::from_secs(10),
        ..CapsConfig::default()
    };
    let defaults = OpPolicyDefaults {
        timeout: Some(ConfigDuration::from_secs(10)),
        ..OpPolicyDefaults::default()
    };

    let built = ClusterPolicy::new(&defaults, &AuthzDefaults::default(), &[], &caps);

    assert_eq!(built.map(|policy| policy.caps().clone()), Ok(caps));
}

#[test]
fn group_override_exceeding_max_group_max_in_flight_is_rejected() {
    let caps = CapsConfig {
        max_group_max_in_flight: Some(50),
        ..CapsConfig::default()
    };

    let defaults = OpPolicyDefaults {
        group_max_in_flight: Some(50),
        ..OpPolicyDefaults::default()
    };

    let error = ClusterPolicy::new(
        &defaults,
        &AuthzDefaults::default(),
        &[
            group_override(&["acme.*"], "billing", 50),
            group_override(&["acme.*"], "shipping", 51),
        ],
        &caps,
    )
    .expect_err("override exceeds the cap");

    assert_eq!(
        error.problems(),
        [ClusterPolicyProblem::CapExceeded(CapViolation {
            field: PolicyField::GroupMaxInFlight,
            group: Some(group("shipping")),
            value: ExceedingValue::Set(LimitValue::Count(51)),
            cap: Cap::MaxGroupMaxInFlight,
            cap_value: LimitValue::Count(50),
            source: SourceLayer::GroupOverride,
        })]
    );
}

#[test]
fn every_exceeded_cap_is_reported_together() {
    let caps = CapsConfig {
        max_group_max_in_flight: Some(50),
        ..CapsConfig::default()
    };
    let defaults = OpPolicyDefaults {
        timeout: Some(ConfigDuration::from_hours(5)),
        attempt_timeout: Some(ConfigDuration::from_mins(1)),
        group_max_in_flight: Some(50),
        ..OpPolicyDefaults::default()
    };

    let error = ClusterPolicy::new(
        &defaults,
        &AuthzDefaults::default(),
        &[group_override(&["acme.*"], "shipping", 51)],
        &caps,
    )
    .expect_err("defaults and override exceed their caps");

    assert_eq!(
        error.problems(),
        [
            ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::Timeout,
                group: None,
                value: ExceedingValue::Set(LimitValue::Duration(ConfigDuration::from_hours(5))),
                cap: Cap::MaxTimeout,
                cap_value: LimitValue::Duration(ConfigDuration::from_hours(4)),
                source: SourceLayer::Cluster,
            }),
            ClusterPolicyProblem::CapExceeded(CapViolation {
                field: PolicyField::GroupMaxInFlight,
                group: Some(group("shipping")),
                value: ExceedingValue::Set(LimitValue::Count(51)),
                cap: Cap::MaxGroupMaxInFlight,
                cap_value: LimitValue::Count(50),
                source: SourceLayer::GroupOverride,
            }),
        ]
    );
    assert_eq!(
        error.to_string(),
        "invalid cluster Op Policy: timeout = 5h (from cluster) exceeds caps.max_timeout = 4h; \
         group_max_in_flight for group shipping = 51 (from group_override) exceeds caps.max_group_max_in_flight = 50"
    );
}

#[test]
fn cluster_policy_is_built_from_the_cluster_config() {
    let config = ClusterConfig::from_yaml(
        "\
cluster: { name: test }
backend: { kind: memory }
listeners: [{ name: internal, kind: grpc, bind: '0.0.0.0:7700' }]
defaults:
  op_policy:
    delivery: AT_LEAST_ONCE
auth:
  authz:
    default_call: 'true'
groups:
  overrides:
    - ops: ['acme.orders.v1.*']
      group: billing
      group_max_in_flight: 40
caps:
  max_timeout: 1m
",
    )
    .expect("config parses");

    let cluster = ClusterPolicy::from_config(&config).expect("cluster policy is valid");
    let policy = resolve(&cluster, None, None);

    assert_eq!(
        policy.delivery,
        Sourced::new(Delivery::AtLeastOnce, SourceLayer::Cluster)
    );
    assert_eq!(
        policy.authz.call,
        Sourced::new(CelExpression::new("true"), SourceLayer::Cluster)
    );
    assert_eq!(policy.group_max_in_flight.per_group.len(), 1);
    assert_eq!(cluster.caps().max_timeout, ConfigDuration::from_mins(1));
}
