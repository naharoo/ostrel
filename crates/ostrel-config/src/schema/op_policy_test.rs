use crate::ConfigDuration;

use ostrel_proto::identifiers::GroupName;
use ostrel_proto::ostrel::{self as proto, collect, group_selection};

use super::*;
use crate::test_support::{parse_section, parse_with, section_error};
use crate::{ByteSize, CelExpression, Location};

fn group(name: &str) -> GroupName {
    name.parse().expect("test group name is valid")
}

#[test]
fn absent_op_policy_defaults_leave_every_field_unset() {
    let defaults: DefaultsConfig = parse_section("{}");
    assert_eq!(defaults.op_policy, OpPolicyDefaults::default());
    assert_eq!(defaults.op_policy.timeout, None);
    assert_eq!(defaults.op_policy.expose, Vec::<String>::new());
}

#[test]
fn appendix_b_op_policy_defaults_are_read() {
    let policy: OpPolicyDefaults = parse_section(
        "timeout: 30s\nidempotency: { window: 1h }\nretry: { max_attempts: 1 }\nstream: { window_items: 64, idle_timeout: 5m }\n",
    );
    assert_eq!(policy.timeout, Some(ConfigDuration::from_secs(30)));
    assert_eq!(
        policy.idempotency.window,
        Some(ConfigDuration::from_hours(1))
    );
    assert_eq!(policy.retry.max_attempts, Some(1));
    assert_eq!(policy.stream.window_items, Some(64));
    assert_eq!(
        policy.stream.idle_timeout,
        Some(ConfigDuration::from_mins(5))
    );
    assert_eq!(policy.stream.window_bytes, None);
}

#[test]
fn every_cluster_settable_field_is_read() {
    let policy: OpPolicyDefaults = parse_section(
        "\
dispatch: BROADCAST
delivery: AT_LEAST_ONCE
timeout: 1m
attempt_timeout: 20s
wait_for_responder: 5s
idempotency: { window: 2h, scope: tenant, max_cached_result_bytes: 128KiB }
retry:
  max_attempts: 3
  backoff: { initial: 100ms, multiplier: 1.5, max: 5s, jitter: EQUAL }
  retry_on: [NO_RESPONDERS, OVERLOADED, ATTEMPT_TIMEOUT]
  prefer_different_responder: false
max_redeliveries: 2
expose: [internal, public]
group_selection: { mode: TARGETED, preferred: [a, b], target: \"'tenant-' + tenant\" }
collect: { policy: QUORUM, quorum: 2 }
stream: { window_items: 32, window_bytes: 512KiB, max_item_bytes: 256KiB, max_items: 1000, idle_timeout: 1m, validate_items: false }
progress_interval: 10s
max_request_bytes: 2MiB
max_response_bytes: 3145728
group_max_in_flight: 50
result_retention: 30m
encrypt_payloads: true
inspectable: true
log_payloads: false
json_unknown_fields: IGNORE
forward_token: true
",
    );
    assert_eq!(
        policy,
        OpPolicyDefaults {
            dispatch: Some(proto::Dispatch::Broadcast),
            delivery: Some(proto::Delivery::AtLeastOnce),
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
                    jitter: Some(proto::Jitter::Equal),
                },
                retry_on: vec![
                    proto::RetryOn::NoResponders,
                    proto::RetryOn::Overloaded,
                    proto::RetryOn::AttemptTimeout
                ],
                prefer_different_responder: Some(false),
            },
            max_redeliveries: Some(2),
            expose: vec!["internal".to_owned(), "public".to_owned()],
            group_selection: GroupSelectionDefaults {
                mode: Some(group_selection::Mode::Targeted),
                preferred: vec![group("a"), group("b")],
                target: Some(CelExpression::new("'tenant-' + tenant")),
            },
            collect: CollectDefaults {
                policy: Some(collect::Policy::Quorum),
                quorum: Some(2)
            },
            stream: StreamDefaults {
                window_items: Some(32),
                window_bytes: Some(ByteSize::from_kib(512)),
                max_item_bytes: Some(ByteSize::from_kib(256)),
                max_items: Some(1000),
                idle_timeout: Some(ConfigDuration::from_mins(1)),
                validate_items: Some(false),
            },
            progress_interval: Some(ConfigDuration::from_secs(10)),
            max_request_bytes: Some(ByteSize::from_mib(2)),
            max_response_bytes: Some(ByteSize::from_mib(3)),
            group_max_in_flight: Some(50),
            result_retention: Some(ConfigDuration::from_mins(30)),
            encrypt_payloads: Some(true),
            inspectable: Some(true),
            log_payloads: Some(false),
            json_unknown_fields: Some(proto::JsonUnknownFields::Ignore),
            forward_token: Some(true),
        }
    );
}

#[test]
fn every_retry_on_value_is_accepted() {
    let retry: RetryDefaults = parse_section(
        "retry_on: [NO_RESPONDERS, THROTTLED, OVERLOADED, APP_ERROR_RETRYABLE, UNAVAILABLE, RESPONDER_LOST, RESPONDER_FAILED, ATTEMPT_TIMEOUT]\n",
    );
    assert_eq!(retry.retry_on.len(), 8);
}

#[test]
fn unspecified_enum_values_are_rejected() {
    for yaml in [
        "dispatch: DISPATCH_UNSPECIFIED\n",
        "delivery: DELIVERY_UNSPECIFIED\n",
        "json_unknown_fields: JSON_UNKNOWN_FIELDS_UNSPECIFIED\n",
        "retry: { retry_on: [RETRY_ON_UNSPECIFIED] }\n",
        "retry: { backoff: { jitter: JITTER_UNSPECIFIED } }\n",
        "group_selection: { mode: MODE_UNSPECIFIED }\n",
        "collect: { policy: POLICY_UNSPECIFIED }\n",
    ] {
        let error = section_error::<OpPolicyDefaults>(yaml);
        assert!(error.message().contains("UNSPECIFIED"), "{yaml}: {error}");
    }
}

#[test]
fn lowercase_enum_spelling_is_rejected() {
    let error = section_error::<OpPolicyDefaults>("dispatch: unicast\n");
    assert!(error.message().contains("unicast"), "{error}");
}

#[test]
fn per_op_only_fields_are_rejected_at_the_cluster_layer() {
    for (yaml, key) in [
        ("errors: [acme.v1.Err]\n", "errors"),
        ("authz: { call: \"true\" }\n", "authz"),
        ("quotas: []\n", "quotas"),
        ("idempotency: { key_field: id }\n", "key_field"),
        ("idempotency: { key_header: true }\n", "key_header"),
    ] {
        let error = section_error::<OpPolicyDefaults>(yaml);
        assert!(
            error.message().contains(&format!("unknown field `{key}`")),
            "{yaml}: {error}"
        );
    }
}

#[test]
fn op_policy_size_rejects_invalid_unit() {
    let error = section_error::<OpPolicyDefaults>("max_request_bytes: 1mb\n");
    assert!(
        error.message().contains("unknown size unit `mb`"),
        "{error}"
    );
}

#[test]
fn op_policy_duration_rejects_missing_unit() {
    let error = parse_with("defaults:\n  op_policy:\n    timeout: \"30\"\n").unwrap_err();
    assert!(error.message().contains("expected a duration"), "{error}");
    assert_eq!(error.location().map(|l| l.line), Some(11));
}

#[test]
fn invalid_preferred_group_name_is_a_parse_error_at_its_entry() {
    let error = parse_with(
        "defaults:\n  op_policy:\n    group_selection:\n      preferred: [eu-west, Billing]\n",
    )
    .expect_err("preferred group name is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"Billing\", expected a group name (group name must start with a lowercase ASCII letter or digit, found 'B')"
    );
    assert_eq!(
        error.location(),
        Some(Location {
            line: 12,
            column: 28
        })
    );
}

#[test]
fn unspecified_delivery_is_a_parse_error_at_its_key() {
    let error = parse_with("defaults:\n  op_policy:\n    delivery: DELIVERY_UNSPECIFIED\n")
        .expect_err("unspecified delivery is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"DELIVERY_UNSPECIFIED\", expected one of `AT_MOST_ONCE`, `AT_LEAST_ONCE`"
    );
    assert_eq!(
        error.location(),
        Some(Location {
            line: 11,
            column: 5
        })
    );
}
