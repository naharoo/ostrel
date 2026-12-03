use std::time::Duration;

use ostrel_config::{AuthzDefaults, ByteSize, CapsConfig, OpPolicyDefaults};
use ostrel_proto::identifiers::GroupName;
use ostrel_proto::ostrel as proto;

use super::*;
use crate::op_policy::{
    ClusterPolicy, EffectiveOpPolicy, PolicyField, SourceLayer, Sourced, builtin_policy,
};

const MIB: u64 = 1 << 20;

fn cluster(caps: &CapsConfig) -> ClusterPolicy {
    ClusterPolicy::new(
        &OpPolicyDefaults::default(),
        &AuthzDefaults::default(),
        &[],
        caps,
    )
    .expect("cluster policy is valid")
}

fn resolve(op_options: &proto::OpOptions) -> EffectiveOpPolicy {
    cluster(&CapsConfig::default())
        .resolve(
            &"acme.orders.v1.Orders/Create"
                .parse()
                .expect("test OpId is valid"),
            None,
            Some(op_options),
        )
        .expect("options are valid")
}

fn violations_with(caps: &CapsConfig, op_options: &proto::OpOptions) -> Vec<CapViolation> {
    cap_violations(&resolve(op_options), caps)
}

fn violations(op_options: &proto::OpOptions) -> Vec<CapViolation> {
    violations_with(&CapsConfig::default(), op_options)
}

fn violation(
    field: PolicyField,
    value: LimitValue,
    cap: Cap,
    cap_value: LimitValue,
) -> CapViolation {
    CapViolation {
        field,
        group: None,
        value: ExceedingValue::Set(value),
        cap,
        cap_value,
        source: SourceLayer::Op,
    }
}

fn duration(text: &str) -> LimitValue {
    LimitValue::Duration(ostrel_config::parse_duration(text).expect("test duration is valid"))
}

fn bytes(count: u64) -> LimitValue {
    LimitValue::Bytes(ByteSize::from_bytes(count))
}

fn stream(options: proto::StreamOptions) -> proto::OpOptions {
    proto::OpOptions {
        stream: Some(options),
        ..proto::OpOptions::default()
    }
}

fn idempotency(options: proto::Idempotency) -> proto::OpOptions {
    proto::OpOptions {
        idempotency: Some(options),
        ..proto::OpOptions::default()
    }
}

#[test]
fn builtin_policy_is_within_the_default_caps() {
    let cluster = cluster(&CapsConfig::default());

    assert_eq!(cluster.check_caps(&builtin_policy()), Ok(()));
}

#[test]
fn timeout_is_capped_by_max_timeout() {
    let at = |text: &str| proto::OpOptions {
        timeout: Some(text.to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at("4h")), []);
    assert_eq!(
        violations(&at("4h1ms")),
        [
            violation(
                PolicyField::Timeout,
                duration("4h1ms"),
                Cap::MaxTimeout,
                duration("4h")
            ),
            CapViolation {
                field: PolicyField::AttemptTimeout,
                group: None,
                value: ExceedingValue::UnsetBoundedBy {
                    field: PolicyField::Timeout,
                    bound: duration("4h1ms"),
                },
                cap: Cap::MaxAttemptTimeout,
                cap_value: duration("4h"),
                source: SourceLayer::Op,
            },
        ]
    );
}

#[test]
fn attempt_timeout_is_capped_by_max_timeout_when_max_attempt_timeout_is_unset() {
    let at = |text: &str| proto::OpOptions {
        attempt_timeout: Some(text.to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at("4h")), []);
    assert_eq!(
        violations(&at("4h1ms")),
        [violation(
            PolicyField::AttemptTimeout,
            duration("4h1ms"),
            Cap::MaxAttemptTimeout,
            duration("4h")
        )]
    );
}

#[test]
fn attempt_timeout_is_capped_by_max_attempt_timeout() {
    let caps = CapsConfig {
        max_attempt_timeout: Some(Duration::from_mins(1)),
        ..CapsConfig::default()
    };
    let at = |text: &str| proto::OpOptions {
        attempt_timeout: Some(text.to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations_with(&caps, &at("1m")), []);
    assert_eq!(
        violations_with(&caps, &at("1m1ms")),
        [violation(
            PolicyField::AttemptTimeout,
            duration("1m1ms"),
            Cap::MaxAttemptTimeout,
            duration("1m")
        )]
    );
}

#[test]
fn wait_for_responder_is_capped_by_max_wait_for_responder() {
    let at = |text: &str| proto::OpOptions {
        wait_for_responder: Some(text.to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at("1h")), []);
    assert_eq!(
        violations(&at("1h1ms")),
        [violation(
            PolicyField::WaitForResponder,
            duration("1h1ms"),
            Cap::MaxWaitForResponder,
            duration("1h")
        )]
    );
}

#[test]
fn idempotency_window_is_capped_by_max_dedup_window() {
    let at = |text: &str| {
        idempotency(proto::Idempotency {
            window: Some(text.to_owned()),
            ..proto::Idempotency::default()
        })
    };

    assert_eq!(violations(&at("7d")), []);
    assert_eq!(
        violations(&at("7d1ms")),
        [violation(
            PolicyField::IdempotencyWindow,
            duration("7d1ms"),
            Cap::MaxDedupWindow,
            duration("7d")
        )]
    );
}

#[test]
fn cached_result_size_is_capped_by_max_cached_result_bytes() {
    let at = |size| {
        idempotency(proto::Idempotency {
            max_cached_result_bytes: Some(size),
            ..proto::Idempotency::default()
        })
    };

    assert_eq!(violations(&at(4 * MIB)), []);
    assert_eq!(
        violations(&at(4 * MIB + 1)),
        [violation(
            PolicyField::IdempotencyMaxCachedResultBytes,
            bytes(4 * MIB + 1),
            Cap::MaxCachedResultBytes,
            bytes(4 * MIB)
        )]
    );
}

#[test]
fn retry_max_attempts_is_capped_by_max_retry_attempts() {
    let at = |attempts| proto::OpOptions {
        retry: Some(proto::Retry {
            max_attempts: Some(attempts),
            ..proto::Retry::default()
        }),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at(10)), []);
    assert_eq!(
        violations(&at(11)),
        [violation(
            PolicyField::RetryMaxAttempts,
            LimitValue::Count(11),
            Cap::MaxRetryAttempts,
            LimitValue::Count(10)
        )]
    );
}

#[test]
fn max_redeliveries_is_capped_by_the_max_redeliveries_cap() {
    let at = |redeliveries| proto::OpOptions {
        max_redeliveries: Some(redeliveries),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at(10)), []);
    assert_eq!(
        violations(&at(11)),
        [violation(
            PolicyField::MaxRedeliveries,
            LimitValue::Count(11),
            Cap::MaxRedeliveries,
            LimitValue::Count(10)
        )]
    );
}

#[test]
fn max_request_bytes_is_capped_by_the_max_request_bytes_cap() {
    let at = |size| proto::OpOptions {
        max_request_bytes: Some(size),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at(16 * MIB)), []);
    assert_eq!(
        violations(&at(16 * MIB + 1)),
        [violation(
            PolicyField::MaxRequestBytes,
            bytes(16 * MIB + 1),
            Cap::MaxRequestBytes,
            bytes(16 * MIB)
        )]
    );
}

#[test]
fn max_response_bytes_is_capped_by_the_max_response_bytes_cap() {
    let at = |size| proto::OpOptions {
        max_response_bytes: Some(size),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at(16 * MIB)), []);
    assert_eq!(
        violations(&at(16 * MIB + 1)),
        [violation(
            PolicyField::MaxResponseBytes,
            bytes(16 * MIB + 1),
            Cap::MaxResponseBytes,
            bytes(16 * MIB)
        )]
    );
}

#[test]
fn result_retention_is_capped_by_max_result_retention() {
    let at = |text: &str| proto::OpOptions {
        result_retention: Some(text.to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations(&at("24h")), []);
    assert_eq!(
        violations(&at("24h1ms")),
        [violation(
            PolicyField::ResultRetention,
            duration("24h1ms"),
            Cap::MaxResultRetention,
            duration("24h")
        )]
    );
}

#[test]
fn stream_window_items_is_capped_by_max_stream_window_items() {
    let at = |items| {
        stream(proto::StreamOptions {
            window_items: Some(items),
            ..proto::StreamOptions::default()
        })
    };

    assert_eq!(violations(&at(4096)), []);
    assert_eq!(
        violations(&at(4097)),
        [violation(
            PolicyField::StreamWindowItems,
            LimitValue::Count(4097),
            Cap::MaxStreamWindowItems,
            LimitValue::Count(4096)
        )]
    );
}

#[test]
fn stream_window_bytes_is_capped_by_max_stream_window_bytes() {
    let at = |size| {
        stream(proto::StreamOptions {
            window_bytes: Some(size),
            ..proto::StreamOptions::default()
        })
    };

    assert_eq!(violations(&at(64 * MIB)), []);
    assert_eq!(
        violations(&at(64 * MIB + 1)),
        [violation(
            PolicyField::StreamWindowBytes,
            bytes(64 * MIB + 1),
            Cap::MaxStreamWindowBytes,
            bytes(64 * MIB)
        )]
    );
}

#[test]
fn stream_max_item_bytes_is_capped_by_max_item_bytes() {
    let at = |size| {
        stream(proto::StreamOptions {
            max_item_bytes: Some(size),
            ..proto::StreamOptions::default()
        })
    };

    assert_eq!(violations(&at(16 * MIB)), []);
    assert_eq!(
        violations(&at(16 * MIB + 1)),
        [violation(
            PolicyField::StreamMaxItemBytes,
            bytes(16 * MIB + 1),
            Cap::MaxItemBytes,
            bytes(16 * MIB)
        )]
    );
}

#[test]
fn stream_idle_timeout_is_capped_by_max_idle_timeout() {
    let at = |text: &str| {
        stream(proto::StreamOptions {
            idle_timeout: Some(text.to_owned()),
            ..proto::StreamOptions::default()
        })
    };

    assert_eq!(violations(&at("24h")), []);
    assert_eq!(
        violations(&at("24h1ms")),
        [violation(
            PolicyField::StreamIdleTimeout,
            duration("24h1ms"),
            Cap::MaxIdleTimeout,
            duration("24h")
        )]
    );
}

#[test]
fn group_max_in_flight_is_capped_by_max_group_max_in_flight() {
    let caps = CapsConfig {
        max_group_max_in_flight: Some(100_000),
        ..CapsConfig::default()
    };
    let at = |limit| proto::OpOptions {
        group_max_in_flight: Some(limit),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations_with(&caps, &at(100_000)), []);
    assert_eq!(
        violations_with(&caps, &at(100_001)),
        [violation(
            PolicyField::GroupMaxInFlight,
            LimitValue::Count(100_001),
            Cap::MaxGroupMaxInFlight,
            LimitValue::Count(100_000)
        )]
    );
}

#[test]
fn per_group_limit_is_capped_by_max_group_max_in_flight() {
    let caps = CapsConfig {
        max_group_max_in_flight: Some(5),
        ..CapsConfig::default()
    };
    let billing: GroupName = "billing".parse().expect("test group name is valid");
    let mut policy = resolve(&proto::OpOptions {
        group_max_in_flight: Some(5),
        ..proto::OpOptions::default()
    });
    policy
        .group_max_in_flight
        .per_group
        .insert(billing.clone(), Sourced::new(6, SourceLayer::GroupOverride));

    assert_eq!(
        cap_violations(&policy, &caps),
        [CapViolation {
            field: PolicyField::GroupMaxInFlight,
            group: Some(billing),
            value: ExceedingValue::Set(LimitValue::Count(6)),
            cap: Cap::MaxGroupMaxInFlight,
            cap_value: LimitValue::Count(5),
            source: SourceLayer::GroupOverride,
        }]
    );
}

#[test]
fn unset_attempt_timeout_is_bounded_by_the_timeout() {
    let caps = CapsConfig {
        max_attempt_timeout: Some(Duration::from_mins(10)),
        ..CapsConfig::default()
    };
    let at = |text: &str| proto::OpOptions {
        timeout: Some(text.to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations_with(&caps, &at("10m")), []);
    assert_eq!(
        violations_with(&caps, &at("1h")),
        [CapViolation {
            field: PolicyField::AttemptTimeout,
            group: None,
            value: ExceedingValue::UnsetBoundedBy {
                field: PolicyField::Timeout,
                bound: duration("1h"),
            },
            cap: Cap::MaxAttemptTimeout,
            cap_value: duration("10m"),
            source: SourceLayer::Op,
        }]
    );
}

#[test]
fn set_attempt_timeout_is_capped_on_its_own_even_below_a_longer_timeout() {
    let caps = CapsConfig {
        max_attempt_timeout: Some(Duration::from_mins(10)),
        ..CapsConfig::default()
    };
    let options = proto::OpOptions {
        timeout: Some("1h".to_owned()),
        attempt_timeout: Some("10m".to_owned()),
        ..proto::OpOptions::default()
    };

    assert_eq!(violations_with(&caps, &options), []);
}

#[test]
fn unlimited_group_max_in_flight_exceeds_a_set_cap() {
    let caps = CapsConfig {
        max_group_max_in_flight: Some(100),
        ..CapsConfig::default()
    };

    assert_eq!(
        cap_violations(&builtin_policy(), &caps),
        [CapViolation {
            field: PolicyField::GroupMaxInFlight,
            group: None,
            value: ExceedingValue::Unlimited,
            cap: Cap::MaxGroupMaxInFlight,
            cap_value: LimitValue::Count(100),
            source: SourceLayer::Builtin,
        }]
    );
}

#[test]
fn group_max_in_flight_is_unbounded_without_max_group_max_in_flight() {
    let caps = CapsConfig::default();
    let billing: GroupName = "billing".parse().expect("test group name is valid");
    let mut policy = resolve(&proto::OpOptions {
        group_max_in_flight: Some(u32::MAX),
        ..proto::OpOptions::default()
    });
    policy
        .group_max_in_flight
        .per_group
        .insert(billing, Sourced::new(u32::MAX, SourceLayer::GroupOverride));

    assert_eq!(caps.max_group_max_in_flight, None);
    assert_eq!(cap_violations(&policy, &caps), []);
    assert_eq!(cap_violations(&builtin_policy(), &caps), []);
}

#[test]
fn unset_attempt_timeout_violation_names_the_bound_it_used() {
    let found = CapViolation {
        field: PolicyField::AttemptTimeout,
        group: None,
        value: ExceedingValue::UnsetBoundedBy {
            field: PolicyField::Timeout,
            bound: duration("6h"),
        },
        cap: Cap::MaxAttemptTimeout,
        cap_value: duration("4h"),
        source: SourceLayer::Op,
    };

    assert_eq!(
        found.to_string(),
        "attempt_timeout = unset, bounded by timeout = 6h (from op) exceeds caps.max_attempt_timeout = 4h"
    );
}

#[test]
fn unlimited_violation_names_the_value_unlimited() {
    let found = CapViolation {
        field: PolicyField::GroupMaxInFlight,
        group: None,
        value: ExceedingValue::Unlimited,
        cap: Cap::MaxGroupMaxInFlight,
        cap_value: LimitValue::Count(100),
        source: SourceLayer::Builtin,
    };

    assert_eq!(
        found.to_string(),
        "group_max_in_flight = unlimited (from builtin) exceeds caps.max_group_max_in_flight = 100"
    );
}

#[test]
fn every_exceeded_cap_is_reported_together_and_nothing_is_clamped() {
    let options = proto::OpOptions {
        timeout: Some("5h".to_owned()),
        max_redeliveries: Some(99),
        stream: Some(proto::StreamOptions {
            window_items: Some(5000),
            ..proto::StreamOptions::default()
        }),
        ..proto::OpOptions::default()
    };
    let policy = resolve(&options);

    let exceeded = cluster(&CapsConfig::default())
        .check_caps(&policy)
        .expect_err("caps are exceeded");

    let caps: Vec<Cap> = exceeded
        .violations()
        .iter()
        .map(|found| found.cap)
        .collect();
    assert_eq!(
        caps,
        [
            Cap::MaxTimeout,
            Cap::MaxAttemptTimeout,
            Cap::MaxRedeliveries,
            Cap::MaxStreamWindowItems
        ]
    );
    assert_eq!(policy.timeout.value, Duration::from_hours(5));
    assert_eq!(policy.max_redeliveries.value, 99);
}

#[test]
fn violation_names_the_field_value_source_and_cap() {
    let found = violation(
        PolicyField::RetryMaxAttempts,
        LimitValue::Count(11),
        Cap::MaxRetryAttempts,
        LimitValue::Count(10),
    );

    assert_eq!(
        found.to_string(),
        "retry.max_attempts = 11 (from op) exceeds caps.max_retry_attempts = 10"
    );
}

#[test]
fn violation_of_a_group_limit_names_the_group() {
    let found = CapViolation {
        field: PolicyField::GroupMaxInFlight,
        group: Some("billing".parse().expect("test group name is valid")),
        value: ExceedingValue::Set(LimitValue::Count(6)),
        cap: Cap::MaxGroupMaxInFlight,
        cap_value: LimitValue::Count(5),
        source: SourceLayer::GroupOverride,
    };

    assert_eq!(
        found.to_string(),
        "group_max_in_flight for group billing = 6 (from group_override) exceeds caps.max_group_max_in_flight = 5"
    );
}

#[test]
fn limit_values_display_in_config_units() {
    assert_eq!(duration("1h30m").to_string(), "1h30m");
    assert_eq!(duration("0s").to_string(), "0s");
    assert_eq!(bytes(2048).to_string(), "2048 bytes");
    assert_eq!(LimitValue::Count(3).to_string(), "3");
}

#[test]
fn every_cap_names_its_config_key() {
    let keys: Vec<&str> = Cap::ALL.iter().map(|cap| cap.config_key()).collect();

    assert_eq!(
        keys,
        [
            "caps.max_timeout",
            "caps.max_attempt_timeout",
            "caps.max_wait_for_responder",
            "caps.max_dedup_window",
            "caps.max_cached_result_bytes",
            "caps.max_retry_attempts",
            "caps.max_redeliveries",
            "caps.max_stream_window_items",
            "caps.max_stream_window_bytes",
            "caps.max_item_bytes",
            "caps.max_idle_timeout",
            "caps.max_request_bytes",
            "caps.max_response_bytes",
            "caps.max_group_max_in_flight",
            "caps.max_result_retention",
        ]
    );
}

#[test]
fn caps_exceeded_names_every_violation() {
    let options = proto::OpOptions {
        timeout: Some("5h".to_owned()),
        max_redeliveries: Some(11),
        ..proto::OpOptions::default()
    };
    let policy = resolve(&options);

    let exceeded = cluster(&CapsConfig::default())
        .check_caps(&policy)
        .expect_err("caps are exceeded");

    assert_eq!(
        exceeded.to_string(),
        "Op Policy exceeds its caps: timeout = 5h (from op) exceeds caps.max_timeout = 4h; \
         attempt_timeout = unset, bounded by timeout = 5h (from op) exceeds caps.max_attempt_timeout = 4h; \
         max_redeliveries = 11 (from op) exceeds caps.max_redeliveries = 10"
    );
}

#[test]
fn sub_millisecond_duration_renders_exactly_instead_of_failing() {
    let value = LimitValue::Duration(Duration::from_millis(1500) + Duration::from_nanos(1));

    assert_eq!(value.to_string(), "1.500000001s");
}

#[test]
fn cap_violation_renders_durations_in_canonical_form() {
    let found = violation(
        PolicyField::Timeout,
        duration("4h1ms"),
        Cap::MaxTimeout,
        duration("4h"),
    );

    assert_eq!(
        found.to_string(),
        "timeout = 4h1ms (from op) exceeds caps.max_timeout = 4h"
    );
}
