use std::collections::BTreeMap;

use ostrel_config::{AuthzDefaults, ByteSize, CelExpression, ConfigDuration};
use ostrel_gateway_proto::ostrel::collect::Policy as CollectPolicy;
use ostrel_gateway_proto::ostrel::group_selection::Mode as GroupSelectionMode;
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch, Jitter, JsonUnknownFields};

use super::*;
use crate::op_policy::PolicyField;

#[test]
fn every_builtin_value_comes_from_the_builtin_layer() {
    let sources = builtin_policy().field_sources();

    assert_eq!(sources.len(), PolicyField::ALL.len());
    for (field, source) in sources {
        assert_eq!(source, SourceLayer::Builtin, "source of {field}");
    }
}

#[test]
fn builtin_dispatch_is_unicast_and_delivery_at_most_once() {
    let policy = builtin_policy();

    assert_eq!(policy.dispatch.value, Dispatch::Unicast);
    assert_eq!(policy.delivery.value, Delivery::AtMostOnce);
}

#[test]
fn builtin_timeouts_are_30s_no_attempt_timeout_and_no_wait_for_responder() {
    let policy = builtin_policy();

    assert_eq!(policy.timeout.value, ConfigDuration::from_secs(30));
    assert_eq!(policy.attempt_timeout.value, None);
    assert_eq!(policy.wait_for_responder.value, ConfigDuration::ZERO);
}

#[test]
fn builtin_idempotency_has_no_key_a_1h_window_the_default_scope_and_256kib_cache() {
    let idempotency = builtin_policy().idempotency;

    assert_eq!(idempotency.key_source.value, None);
    assert_eq!(idempotency.window.value, ConfigDuration::from_hours(1));
    assert_eq!(
        idempotency.scope.value,
        CelExpression::new(DEFAULT_SCOPE_EXPRESSION)
    );
    assert_eq!(
        idempotency.max_cached_result_bytes.value,
        ByteSize::from_kib(256)
    );
}

#[test]
fn builtin_retry_makes_one_attempt_with_full_jitter_exponential_backoff() {
    let retry = builtin_policy().retry;

    assert_eq!(retry.max_attempts.value, 1);
    assert_eq!(
        retry.backoff.initial.value,
        ConfigDuration::from_millis(200)
    );
    assert!((retry.backoff.multiplier.value - 2.0).abs() < f64::EPSILON);
    assert_eq!(retry.backoff.max.value, ConfigDuration::from_secs(10));
    assert_eq!(retry.backoff.jitter.value, Jitter::Full);
    assert_eq!(retry.retry_on.value, []);
    assert!(retry.prefer_different_responder.value);
}

#[test]
fn builtin_max_redeliveries_is_3() {
    assert_eq!(builtin_policy().max_redeliveries.value, 3);
}

#[test]
fn builtin_declares_no_errors_and_no_quotas() {
    let policy = builtin_policy();

    assert_eq!(policy.errors.value, Vec::<String>::new());
    assert_eq!(policy.quotas.value, []);
}

#[test]
fn builtin_authz_rules_are_the_auth_authz_defaults() {
    let authz = builtin_policy().authz;
    let defaults = AuthzDefaults::default();

    assert_eq!(authz.call.value, defaults.default_call);
    assert_eq!(authz.serve.value, defaults.default_serve);
    assert_eq!(authz.cancel.value, defaults.default_cancel);
}

#[test]
fn builtin_expose_is_internal() {
    assert_eq!(builtin_policy().expose.value, [DEFAULT_EXPOSE_LABEL]);
}

#[test]
fn builtin_group_selection_is_any_without_preferred_groups_or_target() {
    let group_selection = builtin_policy().group_selection;

    assert_eq!(group_selection.mode.value, GroupSelectionMode::Any);
    assert_eq!(group_selection.preferred.value, []);
    assert_eq!(group_selection.target.value, None);
}

#[test]
fn builtin_collect_is_all_without_quorum() {
    let collect = builtin_policy().collect;

    assert_eq!(collect.policy.value, CollectPolicy::All);
    assert_eq!(collect.quorum.value, None);
}

#[test]
fn builtin_stream_limits() {
    let stream = builtin_policy().stream;

    assert_eq!(stream.window_items.value, 64);
    assert_eq!(stream.window_bytes.value, ByteSize::from_mib(1));
    assert_eq!(stream.max_item_bytes.value, ByteSize::from_mib(1));
    assert_eq!(stream.max_items.value, None);
    assert_eq!(stream.idle_timeout.value, ConfigDuration::from_mins(5));
    assert!(stream.validate_items.value);
}

#[test]
fn builtin_has_no_progress_interval() {
    assert_eq!(builtin_policy().progress_interval.value, None);
}

#[test]
fn builtin_payload_limits_are_1mib() {
    let policy = builtin_policy();

    assert_eq!(policy.max_request_bytes.value, ByteSize::from_mib(1));
    assert_eq!(policy.max_response_bytes.value, ByteSize::from_mib(1));
}

#[test]
fn builtin_group_max_in_flight_is_unlimited_without_group_overrides() {
    let limits = builtin_policy().group_max_in_flight;

    assert_eq!(limits.default_limit.value, None);
    assert_eq!(limits.per_group, BTreeMap::new());
}

#[test]
fn builtin_result_retention_is_15m() {
    assert_eq!(
        builtin_policy().result_retention.value,
        ConfigDuration::from_mins(15)
    );
}

#[test]
fn builtin_flags_are_off_and_unknown_json_fields_rejected() {
    let policy = builtin_policy();

    assert!(!policy.encrypt_payloads.value);
    assert!(!policy.inspectable.value);
    assert!(!policy.log_payloads.value);
    assert!(!policy.forward_token.value);
    assert_eq!(policy.json_unknown_fields.value, JsonUnknownFields::Reject);
}

#[test]
fn builtin_instance_preference_is_none_with_a_wait_of_two_seconds() {
    let group_selection = builtin_policy().group_selection;

    assert_eq!(group_selection.prefer_instance_labels.value, []);
    assert_eq!(
        group_selection.prefer_instance_wait.value,
        ConfigDuration::from_secs(2)
    );
    assert_eq!(
        group_selection.prefer_instance_wait.source,
        SourceLayer::Builtin
    );
}
