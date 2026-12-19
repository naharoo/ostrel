use std::collections::BTreeMap;

use ostrel_config::{
    AuthzDefaults, BackoffDefaults, ByteSize, CelExpression, CollectDefaults, ConfigDuration,
    DurationError, GroupSelectionDefaults, IdempotencyDefaults, OpPolicyDefaults, RetryDefaults,
    StreamDefaults,
};
use ostrel_gateway_proto::ostrel as proto;
use ostrel_gateway_proto::ostrel::collect::Policy as CollectPolicy;
use ostrel_gateway_proto::ostrel::group_selection::Mode as GroupSelectionMode;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch, Jitter, JsonUnknownFields, RetryOn};
use proto::{collect, group_selection, idempotency, quota};

use super::*;

fn group(name: &str) -> GroupName {
    name.parse().expect("test group name is valid")
}

fn op_layer(options: &proto::OpOptions) -> Result<PolicyLayer, InvalidOptions> {
    PolicyLayer::from_op_options(options, SourceLayer::Op)
}

fn single_problem(options: &proto::OpOptions) -> OptionError {
    let invalid = op_layer(options).expect_err("options are invalid");
    assert_eq!(invalid.problems().len(), 1, "{invalid:?}");
    invalid
        .problems()
        .first()
        .cloned()
        .expect("one problem is present")
}

fn every_option_set() -> proto::OpOptions {
    proto::OpOptions {
        dispatch: proto::Dispatch::Broadcast.into(),
        delivery: proto::Delivery::AtLeastOnce.into(),
        timeout: Some("1m".to_owned()),
        attempt_timeout: Some("20s".to_owned()),
        wait_for_responder: Some("5s".to_owned()),
        idempotency: Some(proto::Idempotency {
            source: Some(idempotency::Source::KeyField("order_id".to_owned())),
            window: Some("24h".to_owned()),
            scope: Some("tenant".to_owned()),
            max_cached_result_bytes: Some(1024),
        }),
        retry: Some(proto::Retry {
            max_attempts: Some(3),
            backoff: Some(proto::Backoff {
                initial: Some("100ms".to_owned()),
                multiplier: Some(1.5),
                max: Some("5s".to_owned()),
                jitter: proto::Jitter::Equal.into(),
            }),
            retry_on: vec![
                proto::RetryOn::NoResponders.into(),
                proto::RetryOn::ResponderLost.into(),
            ],
            prefer_different_responder: Some(false),
        }),
        max_redeliveries: Some(5),
        errors: vec!["OrderAlreadyExists".to_owned()],
        authz: Some(proto::Authz {
            call: Some("true".to_owned()),
            serve: Some("client.id == 'orders'".to_owned()),
            cancel: Some("false".to_owned()),
        }),
        expose: vec!["internal".to_owned(), "public".to_owned()],
        group_selection: Some(proto::GroupSelection {
            prefer_instance_labels: std::collections::HashMap::from([
                ("zone".to_owned(), "b".to_owned()),
                ("tier".to_owned(), "gold".to_owned()),
            ]),
            prefer_instance_wait: Some("5s".to_owned()),
            mode: group_selection::Mode::Targeted.into(),
            preferred: vec!["eu-west".to_owned()],
            target: Some("request.region".to_owned()),
        }),
        collect: Some(proto::Collect {
            policy: collect::Policy::Quorum.into(),
            quorum: Some(2),
        }),
        stream: Some(proto::StreamOptions {
            window_items: Some(8),
            window_bytes: Some(4096),
            max_item_bytes: Some(512),
            max_items: Some(100),
            idle_timeout: Some("30s".to_owned()),
            validate_items: Some(false),
        }),
        progress_interval: Some("10s".to_owned()),
        quotas: vec![orders_quota()],
        max_request_bytes: Some(2048),
        max_response_bytes: Some(4096),
        group_max_in_flight: Some(50),
        result_retention: Some("1h".to_owned()),
        encrypt_payloads: Some(true),
        inspectable: Some(true),
        log_payloads: Some(true),
        json_unknown_fields: proto::JsonUnknownFields::Ignore.into(),
        forward_token: Some(true),
    }
}

fn orders_quota() -> proto::Quota {
    proto::Quota {
        name: "per-tenant".to_owned(),
        kind: quota::Kind::Rate.into(),
        key: "tenant".to_owned(),
        rate_per_second: Some(10.0),
        burst: Some(20),
        max_in_flight: None,
        mode: quota::Mode::Local.into(),
    }
}

#[test]
fn absent_options_contribute_nothing() {
    assert_eq!(
        op_layer(&proto::OpOptions::default()),
        Ok(PolicyLayer::empty(SourceLayer::Op))
    );
}

#[test]
fn layer_from_options_keeps_the_given_source_layer() {
    let layer = PolicyLayer::from_op_options(&proto::OpOptions::default(), SourceLayer::Service)
        .expect("empty options are valid");

    assert_eq!(layer.source, SourceLayer::Service);
}

#[test]
fn every_option_is_read_into_its_typed_value() {
    let layer = op_layer(&every_option_set()).expect("options are valid");

    let expected = PolicyLayer {
        source: SourceLayer::Op,
        dispatch: Some(Dispatch::Broadcast),
        delivery: Some(Delivery::AtLeastOnce),
        timeout: Some(ConfigDuration::from_mins(1)),
        attempt_timeout: Some(ConfigDuration::from_secs(20)),
        wait_for_responder: Some(ConfigDuration::from_secs(5)),
        idempotency_key_source: Some(IdempotencyKeySource::Field("order_id".to_owned())),
        idempotency_window: Some(ConfigDuration::from_hours(24)),
        idempotency_scope: Some(CelExpression::new("tenant")),
        idempotency_max_cached_result_bytes: Some(ByteSize::from_kib(1)),
        retry_max_attempts: Some(3),
        retry_backoff_initial: Some(ConfigDuration::from_millis(100)),
        retry_backoff_multiplier: Some(1.5),
        retry_backoff_max: Some(ConfigDuration::from_secs(5)),
        retry_backoff_jitter: Some(Jitter::Equal),
        retry_on: vec![RetryOn::NoResponders, RetryOn::ResponderLost],
        retry_prefer_different_responder: Some(false),
        max_redeliveries: Some(5),
        errors: vec!["OrderAlreadyExists".to_owned()],
        authz_call: Some(CelExpression::new("true")),
        authz_serve: Some(CelExpression::new("client.id == 'orders'")),
        authz_cancel: Some(CelExpression::new("false")),
        expose: vec!["internal".to_owned(), "public".to_owned()],
        group_selection_mode: Some(GroupSelectionMode::Targeted),
        group_selection_preferred: vec![group("eu-west")],
        group_selection_target: Some(CelExpression::new("request.region")),
        group_selection_prefer_labels: vec![
            ("tier".to_owned(), "gold".to_owned()),
            ("zone".to_owned(), "b".to_owned()),
        ],
        group_selection_prefer_wait: Some(ConfigDuration::from_secs(5)),
        collect_policy: Some(CollectPolicy::Quorum),
        collect_quorum: Some(2),
        stream_window_items: Some(8),
        stream_window_bytes: Some(ByteSize::from_kib(4)),
        stream_max_item_bytes: Some(ByteSize::from_bytes(512)),
        stream_max_items: Some(100),
        stream_idle_timeout: Some(ConfigDuration::from_secs(30)),
        stream_validate_items: Some(false),
        progress_interval: Some(ConfigDuration::from_secs(10)),
        quotas: vec![orders_quota()],
        max_request_bytes: Some(ByteSize::from_kib(2)),
        max_response_bytes: Some(ByteSize::from_kib(4)),
        group_max_in_flight: Some(50),
        result_retention: Some(ConfigDuration::from_hours(1)),
        encrypt_payloads: Some(true),
        inspectable: Some(true),
        log_payloads: Some(true),
        json_unknown_fields: Some(JsonUnknownFields::Ignore),
        forward_token: Some(true),
    };
    assert_eq!(layer, expected);
}

#[test]
fn key_header_option_selects_the_header_key_source() {
    let options = proto::OpOptions {
        idempotency: Some(proto::Idempotency {
            source: Some(idempotency::Source::KeyHeader(true)),
            ..proto::Idempotency::default()
        }),
        ..proto::OpOptions::default()
    };

    let layer = op_layer(&options).expect("options are valid");

    assert_eq!(
        layer.idempotency_key_source,
        Some(IdempotencyKeySource::Header)
    );
}

#[test]
fn key_header_set_to_false_is_rejected() {
    let options = proto::OpOptions {
        idempotency: Some(proto::Idempotency {
            source: Some(idempotency::Source::KeyHeader(false)),
            ..proto::Idempotency::default()
        }),
        ..proto::OpOptions::default()
    };

    assert_eq!(
        single_problem(&options),
        OptionError {
            layer: SourceLayer::Op,
            field: PolicyField::IdempotencyKeySource,
            kind: OptionErrorKind::KeyHeaderFalse,
        }
    );
}

#[test]
fn unspecified_enums_are_absent() {
    let options = proto::OpOptions {
        dispatch: proto::Dispatch::Unspecified.into(),
        delivery: proto::Delivery::Unspecified.into(),
        retry: Some(proto::Retry {
            backoff: Some(proto::Backoff {
                jitter: proto::Jitter::Unspecified.into(),
                ..proto::Backoff::default()
            }),
            ..proto::Retry::default()
        }),
        group_selection: Some(proto::GroupSelection {
            mode: group_selection::Mode::Unspecified.into(),
            ..proto::GroupSelection::default()
        }),
        collect: Some(proto::Collect {
            policy: collect::Policy::Unspecified.into(),
            quorum: None,
        }),
        json_unknown_fields: proto::JsonUnknownFields::Unspecified.into(),
        ..proto::OpOptions::default()
    };

    assert_eq!(op_layer(&options), Ok(PolicyLayer::empty(SourceLayer::Op)));
}

#[test]
fn unknown_enum_numbers_are_rejected_for_every_enum_field() {
    let options = proto::OpOptions {
        dispatch: 9,
        delivery: 9,
        retry: Some(proto::Retry {
            backoff: Some(proto::Backoff {
                jitter: 9,
                ..proto::Backoff::default()
            }),
            ..proto::Retry::default()
        }),
        group_selection: Some(proto::GroupSelection {
            mode: 9,
            ..proto::GroupSelection::default()
        }),
        collect: Some(proto::Collect {
            policy: 9,
            quorum: None,
        }),
        json_unknown_fields: 9,
        ..proto::OpOptions::default()
    };

    let invalid = op_layer(&options).expect_err("unknown enum numbers are invalid");

    let unknown = |field| OptionError {
        layer: SourceLayer::Op,
        field,
        kind: OptionErrorKind::UnknownEnumValue { value: 9 },
    };
    assert_eq!(
        invalid.problems(),
        [
            unknown(PolicyField::Dispatch),
            unknown(PolicyField::Delivery),
            unknown(PolicyField::RetryBackoffJitter),
            unknown(PolicyField::GroupSelectionMode),
            unknown(PolicyField::CollectPolicy),
            unknown(PolicyField::JsonUnknownFields),
        ]
    );
}

#[test]
fn unspecified_retry_on_entry_is_rejected() {
    let options = proto::OpOptions {
        retry: Some(proto::Retry {
            retry_on: vec![
                proto::RetryOn::Overloaded.into(),
                proto::RetryOn::Unspecified.into(),
            ],
            ..proto::Retry::default()
        }),
        ..proto::OpOptions::default()
    };

    assert_eq!(
        single_problem(&options),
        OptionError {
            layer: SourceLayer::Op,
            field: PolicyField::RetryRetryOn,
            kind: OptionErrorKind::UnspecifiedListEntry,
        }
    );
}

#[test]
fn unknown_retry_on_entry_is_rejected() {
    let options = proto::OpOptions {
        retry: Some(proto::Retry {
            retry_on: vec![42],
            ..proto::Retry::default()
        }),
        ..proto::OpOptions::default()
    };

    assert_eq!(
        single_problem(&options),
        OptionError {
            layer: SourceLayer::Op,
            field: PolicyField::RetryRetryOn,
            kind: OptionErrorKind::UnknownEnumValue { value: 42 },
        }
    );
}

#[test]
fn every_retry_on_value_is_mapped() {
    let options = proto::OpOptions {
        retry: Some(proto::Retry {
            retry_on: (1..=8).collect(),
            ..proto::Retry::default()
        }),
        ..proto::OpOptions::default()
    };

    let layer = op_layer(&options).expect("options are valid");

    assert_eq!(
        layer.retry_on,
        [
            RetryOn::NoResponders,
            RetryOn::Throttled,
            RetryOn::Overloaded,
            RetryOn::AppErrorRetryable,
            RetryOn::Unavailable,
            RetryOn::ResponderLost,
            RetryOn::ResponderFailed,
            RetryOn::AttemptTimeout,
        ]
    );
}

#[test]
fn every_enum_value_of_the_scalar_enums_is_mapped() {
    let layer_with = |dispatch, delivery, jitter, mode, policy, json| {
        let options = proto::OpOptions {
            dispatch,
            delivery,
            retry: Some(proto::Retry {
                backoff: Some(proto::Backoff {
                    jitter,
                    ..proto::Backoff::default()
                }),
                ..proto::Retry::default()
            }),
            group_selection: Some(proto::GroupSelection {
                mode,
                ..proto::GroupSelection::default()
            }),
            collect: Some(proto::Collect {
                policy,
                quorum: None,
            }),
            json_unknown_fields: json,
            ..proto::OpOptions::default()
        };
        op_layer(&options).expect("options are valid")
    };

    let first = layer_with(1, 1, 1, 1, 1, 1);
    let second = layer_with(2, 2, 2, 2, 2, 2);
    let third = layer_with(1, 1, 3, 3, 3, 1);

    assert_eq!(
        (first.dispatch, second.dispatch),
        (Some(Dispatch::Unicast), Some(Dispatch::Broadcast))
    );
    assert_eq!(
        (first.delivery, second.delivery),
        (Some(Delivery::AtMostOnce), Some(Delivery::AtLeastOnce))
    );
    assert_eq!(
        [
            first.retry_backoff_jitter,
            second.retry_backoff_jitter,
            third.retry_backoff_jitter
        ],
        [Some(Jitter::None), Some(Jitter::Full), Some(Jitter::Equal)]
    );
    assert_eq!(
        [
            first.group_selection_mode,
            second.group_selection_mode,
            third.group_selection_mode
        ],
        [
            Some(GroupSelectionMode::Any),
            Some(GroupSelectionMode::Preferred),
            Some(GroupSelectionMode::Targeted)
        ]
    );
    assert_eq!(
        [
            first.collect_policy,
            second.collect_policy,
            third.collect_policy
        ],
        [
            Some(CollectPolicy::All),
            Some(CollectPolicy::FirstOk),
            Some(CollectPolicy::Quorum)
        ]
    );
    assert_eq!(
        (first.json_unknown_fields, second.json_unknown_fields),
        (
            Some(JsonUnknownFields::Reject),
            Some(JsonUnknownFields::Ignore)
        )
    );
}

#[test]
fn invalid_duration_is_rejected_with_its_field_and_text() {
    let options = proto::OpOptions {
        timeout: Some("soon".to_owned()),
        ..proto::OpOptions::default()
    };

    let problem = single_problem(&options);

    assert_eq!(
        problem,
        OptionError {
            layer: SourceLayer::Op,
            field: PolicyField::Timeout,
            kind: OptionErrorKind::InvalidDuration {
                text: "soon".to_owned(),
                source: DurationError::MissingNumber {
                    input: "soon".to_owned(),
                },
            },
        }
    );
}

#[test]
fn duration_with_spaces_between_components_is_rejected_with_the_config_error() {
    let options = proto::OpOptions {
        timeout: Some("1h 30m".to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(
        single_problem(&options).kind,
        OptionErrorKind::InvalidDuration {
            text: "1h 30m".to_owned(),
            source: DurationError::UnexpectedCharacter {
                input: "1h 30m".to_owned(),
                character: ' ',
            },
        }
    );
}

#[test]
fn canonical_multi_component_duration_is_accepted() {
    let options = proto::OpOptions {
        timeout: Some("1h30m".to_owned()),
        ..proto::OpOptions::default()
    };

    let layer = op_layer(&options).expect("options are valid");

    assert_eq!(layer.timeout, Some(ConfigDuration::from_mins(90)));
}

#[test]
fn empty_duration_is_rejected() {
    let options = proto::OpOptions {
        result_retention: Some(String::new()),
        ..proto::OpOptions::default()
    };

    let problem = single_problem(&options);

    assert_eq!(problem.field, PolicyField::ResultRetention);
    assert_eq!(
        problem.kind,
        OptionErrorKind::InvalidDuration {
            text: String::new(),
            source: DurationError::Empty,
        }
    );
}

#[test]
fn every_invalid_duration_is_reported_together() {
    let bad = || Some("forever".to_owned());
    let options = proto::OpOptions {
        timeout: bad(),
        attempt_timeout: bad(),
        wait_for_responder: bad(),
        idempotency: Some(proto::Idempotency {
            window: bad(),
            ..proto::Idempotency::default()
        }),
        retry: Some(proto::Retry {
            backoff: Some(proto::Backoff {
                initial: bad(),
                max: bad(),
                ..proto::Backoff::default()
            }),
            ..proto::Retry::default()
        }),
        stream: Some(proto::StreamOptions {
            idle_timeout: bad(),
            ..proto::StreamOptions::default()
        }),
        progress_interval: bad(),
        result_retention: bad(),
        ..proto::OpOptions::default()
    };

    let invalid = op_layer(&options).expect_err("durations are invalid");

    let fields: Vec<PolicyField> = invalid
        .problems()
        .iter()
        .map(|problem| problem.field)
        .collect();
    assert_eq!(
        fields,
        [
            PolicyField::Timeout,
            PolicyField::AttemptTimeout,
            PolicyField::WaitForResponder,
            PolicyField::IdempotencyWindow,
            PolicyField::RetryBackoffInitial,
            PolicyField::RetryBackoffMax,
            PolicyField::StreamIdleTimeout,
            PolicyField::ProgressInterval,
            PolicyField::ResultRetention,
        ]
    );
}

#[test]
fn zero_duration_is_present_not_absent() {
    let options = proto::OpOptions {
        wait_for_responder: Some("0s".to_owned()),
        ..proto::OpOptions::default()
    };

    let layer = op_layer(&options).expect("options are valid");

    assert_eq!(layer.wait_for_responder, Some(ConfigDuration::ZERO));
}

#[test]
fn invalid_preferred_group_name_is_rejected() {
    let options = proto::OpOptions {
        group_selection: Some(proto::GroupSelection {
            preferred: vec!["eu-west".to_owned(), "EU".to_owned()],
            ..proto::GroupSelection::default()
        }),
        ..proto::OpOptions::default()
    };

    assert_eq!(
        single_problem(&options),
        OptionError {
            layer: SourceLayer::Op,
            field: PolicyField::GroupSelectionPreferred,
            kind: OptionErrorKind::InvalidGroupName {
                text: "EU".to_owned(),
                source: GroupNameError::InvalidFirstCharacter { character: 'E' },
            },
        }
    );
}

#[test]
fn empty_cluster_defaults_contribute_nothing() {
    assert_eq!(
        PolicyLayer::from_cluster_defaults(&OpPolicyDefaults::default(), &AuthzDefaults::default()),
        PolicyLayer::empty(SourceLayer::Cluster)
    );
}

#[test]
fn every_cluster_default_is_read_into_the_cluster_layer() {
    let defaults = OpPolicyDefaults {
        dispatch: Some(Dispatch::Broadcast),
        delivery: Some(Delivery::AtLeastOnce),
        timeout: Some(ConfigDuration::from_mins(1)),
        attempt_timeout: Some(ConfigDuration::from_secs(20)),
        wait_for_responder: Some(ConfigDuration::from_secs(5)),
        idempotency: IdempotencyDefaults {
            window: Some(ConfigDuration::from_hours(2)),
            scope: Some(CelExpression::new("tenant")),
            max_cached_result_bytes: Some(ByteSize::from_kib(128)),
        },
        retry: RetryDefaults {
            max_attempts: Some(3),
            backoff: BackoffDefaults {
                initial: Some(ConfigDuration::from_millis(100)),
                multiplier: Some(1.5),
                max: Some(ConfigDuration::from_secs(5)),
                jitter: Some(Jitter::Equal),
            },
            retry_on: vec![RetryOn::Overloaded],
            prefer_different_responder: Some(false),
        },
        max_redeliveries: Some(4),
        expose: vec!["public".to_owned()],
        group_selection: GroupSelectionDefaults {
            mode: Some(GroupSelectionMode::Preferred),
            preferred: vec![group("eu-west")],
            target: Some(CelExpression::new("tenant")),
            prefer_instance_labels: BTreeMap::from([("zone".to_owned(), "b".to_owned())]),
            prefer_instance_wait: Some(ConfigDuration::from_secs(3)),
        },
        collect: CollectDefaults {
            policy: Some(CollectPolicy::FirstOk),
            quorum: Some(2),
        },
        stream: StreamDefaults {
            window_items: Some(16),
            window_bytes: Some(ByteSize::from_kib(64)),
            max_item_bytes: Some(ByteSize::from_kib(8)),
            max_items: Some(1000),
            idle_timeout: Some(ConfigDuration::from_mins(1)),
            validate_items: Some(false),
        },
        progress_interval: Some(ConfigDuration::from_secs(15)),
        max_request_bytes: Some(ByteSize::from_kib(512)),
        max_response_bytes: Some(ByteSize::from_mib(2)),
        group_max_in_flight: Some(100),
        result_retention: Some(ConfigDuration::from_mins(30)),
        encrypt_payloads: Some(true),
        inspectable: Some(true),
        log_payloads: Some(true),
        json_unknown_fields: Some(JsonUnknownFields::Ignore),
        forward_token: Some(true),
    };

    let layer = PolicyLayer::from_cluster_defaults(&defaults, &AuthzDefaults::default());

    let expected = PolicyLayer {
        dispatch: Some(Dispatch::Broadcast),
        delivery: Some(Delivery::AtLeastOnce),
        timeout: Some(ConfigDuration::from_mins(1)),
        attempt_timeout: Some(ConfigDuration::from_secs(20)),
        wait_for_responder: Some(ConfigDuration::from_secs(5)),
        idempotency_window: Some(ConfigDuration::from_hours(2)),
        idempotency_scope: Some(CelExpression::new("tenant")),
        idempotency_max_cached_result_bytes: Some(ByteSize::from_kib(128)),
        retry_max_attempts: Some(3),
        retry_backoff_initial: Some(ConfigDuration::from_millis(100)),
        retry_backoff_multiplier: Some(1.5),
        retry_backoff_max: Some(ConfigDuration::from_secs(5)),
        retry_backoff_jitter: Some(Jitter::Equal),
        retry_on: vec![RetryOn::Overloaded],
        retry_prefer_different_responder: Some(false),
        max_redeliveries: Some(4),
        expose: vec!["public".to_owned()],
        group_selection_mode: Some(GroupSelectionMode::Preferred),
        group_selection_preferred: vec![group("eu-west")],
        group_selection_target: Some(CelExpression::new("tenant")),
        group_selection_prefer_labels: vec![("zone".to_owned(), "b".to_owned())],
        group_selection_prefer_wait: Some(ConfigDuration::from_secs(3)),
        collect_policy: Some(CollectPolicy::FirstOk),
        collect_quorum: Some(2),
        stream_window_items: Some(16),
        stream_window_bytes: Some(ByteSize::from_kib(64)),
        stream_max_item_bytes: Some(ByteSize::from_kib(8)),
        stream_max_items: Some(1000),
        stream_idle_timeout: Some(ConfigDuration::from_mins(1)),
        stream_validate_items: Some(false),
        progress_interval: Some(ConfigDuration::from_secs(15)),
        max_request_bytes: Some(ByteSize::from_kib(512)),
        max_response_bytes: Some(ByteSize::from_mib(2)),
        group_max_in_flight: Some(100),
        result_retention: Some(ConfigDuration::from_mins(30)),
        encrypt_payloads: Some(true),
        inspectable: Some(true),
        log_payloads: Some(true),
        json_unknown_fields: Some(JsonUnknownFields::Ignore),
        forward_token: Some(true),
        ..PolicyLayer::empty(SourceLayer::Cluster)
    };
    assert_eq!(layer, expected);
}

#[test]
fn cluster_authz_rules_that_differ_from_the_builtin_rules_are_cluster_values() {
    let authz = AuthzDefaults {
        default_call: CelExpression::new("true"),
        ..AuthzDefaults::default()
    };

    let layer = PolicyLayer::from_cluster_defaults(&OpPolicyDefaults::default(), &authz);

    assert_eq!(layer.authz_call, Some(CelExpression::new("true")));
    assert_eq!(layer.authz_serve, None);
    assert_eq!(layer.authz_cancel, None);
}

#[test]
fn every_cluster_authz_rule_is_read() {
    let authz = AuthzDefaults {
        default_call: CelExpression::new("true"),
        default_serve: CelExpression::new("client.id != ''"),
        default_cancel: CelExpression::new("false"),
    };

    let layer = PolicyLayer::from_cluster_defaults(&OpPolicyDefaults::default(), &authz);

    assert_eq!(layer.authz_call, Some(CelExpression::new("true")));
    assert_eq!(
        layer.authz_serve,
        Some(CelExpression::new("client.id != ''"))
    );
    assert_eq!(layer.authz_cancel, Some(CelExpression::new("false")));
}

#[test]
fn invalid_options_name_every_problem_with_its_field_and_layer() {
    let options = proto::OpOptions {
        dispatch: 9,
        timeout: Some("soon".to_owned()),
        ..proto::OpOptions::default()
    };

    let invalid = op_layer(&options).expect_err("options are invalid");

    assert_eq!(
        invalid.to_string(),
        "invalid Op Policy options: dispatch (from op): 9 is not a value of the enum; \
         timeout (from op): `soon` is not a duration"
    );
}

fn preferring(labels: &[(&str, &str)], wait: Option<&str>) -> proto::OpOptions {
    proto::OpOptions {
        group_selection: Some(proto::GroupSelection {
            prefer_instance_labels: labels
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            prefer_instance_wait: wait.map(str::to_owned),
            ..proto::GroupSelection::default()
        }),
        ..proto::OpOptions::default()
    }
}

#[test]
fn instance_labels_are_read_in_name_order_whatever_order_the_map_gives_them() {
    let names = ["tier", "zone", "rack", "arch", "env", "os", "az", "kind"];
    let layer =
        op_layer(&preferring(&names.map(|name| (name, "v")), None)).expect("the labels are valid");

    let read: Vec<&str> = layer
        .group_selection_prefer_labels
        .iter()
        .map(|(name, _value)| name.as_str())
        .collect();
    let mut sorted = names;
    sorted.sort_unstable();
    assert_eq!(read, sorted);
}

#[test]
fn an_instance_wait_that_is_not_a_duration_is_rejected() {
    assert_eq!(
        single_problem(&preferring(&[("zone", "b")], Some("soon"))),
        OptionError {
            layer: SourceLayer::Op,
            field: PolicyField::GroupSelectionPreferInstanceWait,
            kind: OptionErrorKind::InvalidDuration {
                text: "soon".to_owned(),
                source: parse_duration("soon").expect_err("not a duration"),
            },
        }
    );
}

#[test]
fn an_instance_label_with_an_empty_name_or_value_is_rejected() {
    for (name, value) in [("", "b"), ("zone", "")] {
        assert_eq!(
            single_problem(&preferring(&[(name, value)], None)),
            OptionError {
                layer: SourceLayer::Op,
                field: PolicyField::GroupSelectionPreferInstanceLabels,
                kind: OptionErrorKind::EmptyInstanceLabel {
                    name: name.to_owned(),
                    value: value.to_owned(),
                },
            },
            "{name:?}={value:?}"
        );
    }
}
