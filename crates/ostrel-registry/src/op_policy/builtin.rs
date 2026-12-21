use std::collections::BTreeMap;

use ostrel_config::{AuthzDefaults, ByteSize, CelExpression, ConfigDuration, DEFAULT_EXPOSE_LABEL};
use ostrel_gateway_proto::ostrel::{
    Delivery, Dispatch, Jitter, JsonUnknownFields, collect, group_selection,
};

use ostrel_auth::cel::DEFAULT_SCOPE_EXPRESSION;

use super::{
    EffectiveAuthz, EffectiveBackoff, EffectiveCollect, EffectiveGroupSelection,
    EffectiveIdempotency, EffectiveOpPolicy, EffectiveRetry, EffectiveStream, GroupLimits,
    SourceLayer, Sourced,
};

/// The built-in Op Policy, the lowest layer, with every field sourced from [`SourceLayer::Builtin`]. Its
/// authorization rules are the `auth.authz` defaults.
pub fn builtin_policy() -> EffectiveOpPolicy {
    let authz = AuthzDefaults::default();
    EffectiveOpPolicy {
        dispatch: builtin(Dispatch::Unicast),
        delivery: builtin(Delivery::AtMostOnce),
        timeout: builtin(ConfigDuration::from_secs(30)),
        attempt_timeout: builtin(None),
        wait_for_responder: builtin(ConfigDuration::ZERO),
        idempotency: EffectiveIdempotency {
            key_source: builtin(None),
            window: builtin(ConfigDuration::from_hours(1)),
            scope: builtin(CelExpression::new(DEFAULT_SCOPE_EXPRESSION)),
            max_cached_result_bytes: builtin(ByteSize::from_kib(256)),
        },
        retry: EffectiveRetry {
            max_attempts: builtin(1),
            backoff: EffectiveBackoff {
                initial: builtin(ConfigDuration::from_millis(200)),
                multiplier: builtin(2.0),
                max: builtin(ConfigDuration::from_secs(10)),
                jitter: builtin(Jitter::Full),
            },
            retry_on: builtin(Vec::new()),
            prefer_different_responder: builtin(true),
        },
        max_redeliveries: builtin(3),
        errors: builtin(Vec::new()),
        authz: EffectiveAuthz {
            call: builtin(authz.default_call),
            serve: builtin(authz.default_serve),
            cancel: builtin(authz.default_cancel),
        },
        expose: builtin(vec![DEFAULT_EXPOSE_LABEL.to_owned()]),
        group_selection: EffectiveGroupSelection {
            mode: builtin(group_selection::Mode::Any),
            preferred: builtin(Vec::new()),
            target: builtin(None),
            prefer_instance_labels: builtin(Vec::new()),
            prefer_instance_wait: builtin(ConfigDuration::from_secs(2)),
        },
        collect: EffectiveCollect {
            policy: builtin(collect::Policy::All),
            quorum: builtin(None),
        },
        stream: EffectiveStream {
            window_items: builtin(64),
            window_bytes: builtin(ByteSize::from_mib(1)),
            max_item_bytes: builtin(ByteSize::from_mib(1)),
            max_items: builtin(None),
            idle_timeout: builtin(ConfigDuration::from_mins(5)),
            validate_items: builtin(true),
        },
        progress_interval: builtin(None),
        quotas: builtin(Vec::new()),
        max_request_bytes: builtin(ByteSize::from_mib(1)),
        max_response_bytes: builtin(ByteSize::from_mib(1)),
        group_max_in_flight: GroupLimits {
            default_limit: builtin(None),
            per_group: BTreeMap::new(),
        },
        result_retention: builtin(ConfigDuration::from_mins(15)),
        encrypt_payloads: builtin(false),
        inspectable: builtin(false),
        log_payloads: builtin(false),
        json_unknown_fields: builtin(JsonUnknownFields::Reject),
        forward_token: builtin(false),
    }
}

fn builtin<T>(value: T) -> Sourced<T> {
    Sourced::new(value, SourceLayer::Builtin)
}

#[cfg(test)]
#[path = "builtin_test.rs"]
mod builtin_test;
