//! The policy snapshot: the effective Op Policy of a call after caller tightening, as the call record keeps
//! it. Every later decision about the call uses the snapshot, never the current registry state.

use std::collections::HashMap;

use ostrel_config::ConfigDuration;
use ostrel_gateway_proto::ostrel::Quota;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::{PolicySnapshot, policy_snapshot};
use ostrel_registry::op_policy::{
    EffectiveIdempotency, EffectiveOpPolicy, IdempotencyKeySource, PolicyField,
};

/// A duration of the policy that the snapshot cannot hold: its milliseconds do not fit the field.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the op's {field} is out of range")]
pub struct UnrepresentableDuration {
    pub field: PolicyField,
    pub duration: ConfigDuration,
}

/// The snapshot of `policy` for a call with `exchange_pattern`: every value resolved, absence meaning only
/// what the field's comment says.
pub fn policy_snapshot(
    policy: &EffectiveOpPolicy,
    exchange_pattern: ExchangePattern,
) -> Result<PolicySnapshot, UnrepresentableDuration> {
    Ok(PolicySnapshot {
        dispatch: policy.dispatch.value.into(),
        delivery: policy.delivery.value.into(),
        timeout_ms: milliseconds(policy.timeout.value, PolicyField::Timeout)?,
        attempt_timeout_ms: policy
            .attempt_timeout
            .value
            .map(|timeout| milliseconds(timeout, PolicyField::AttemptTimeout))
            .transpose()?,
        wait_for_responder_ms: milliseconds(
            policy.wait_for_responder.value,
            PolicyField::WaitForResponder,
        )?,
        idempotency: idempotency(&policy.idempotency)?,
        retry: Some(retry(policy)?),
        max_redeliveries: policy.max_redeliveries.value,
        errors: policy.errors.value.clone(),
        authz: Some(policy_snapshot::Authz {
            call: policy.authz.call.value.as_str().to_owned(),
            serve: policy.authz.serve.value.as_str().to_owned(),
            cancel: policy.authz.cancel.value.as_str().to_owned(),
        }),
        expose: policy.expose.value.clone(),
        group_selection: Some(group_selection(policy)),
        collect: Some(collect(policy)),
        stream: stream(policy, exchange_pattern)?,
        progress_interval_ms: policy
            .progress_interval
            .value
            .map(|interval| milliseconds(interval, PolicyField::ProgressInterval))
            .transpose()?,
        quotas: quotas(&policy.quotas.value)?,
        max_request_bytes: policy.max_request_bytes.value.bytes(),
        max_response_bytes: policy.max_response_bytes.value.bytes(),
        group_max_in_flight: Some(group_limits(policy)),
        result_retention_ms: milliseconds(
            policy.result_retention.value,
            PolicyField::ResultRetention,
        )?,
        encrypt_payloads: policy.encrypt_payloads.value,
        inspectable: policy.inspectable.value,
        log_payloads: policy.log_payloads.value,
        json_unknown_fields: policy.json_unknown_fields.value.into(),
        forward_token: policy.forward_token.value,
    })
}

fn milliseconds(
    duration: ConfigDuration,
    field: PolicyField,
) -> Result<u64, UnrepresentableDuration> {
    u64::try_from(duration.as_duration().as_millis())
        .map_err(|_too_large| UnrepresentableDuration { field, duration })
}

fn idempotency(
    idempotency: &EffectiveIdempotency,
) -> Result<Option<policy_snapshot::Idempotency>, UnrepresentableDuration> {
    let Some(key_source) = &idempotency.key_source.value else {
        return Ok(None);
    };
    let source = match key_source {
        IdempotencyKeySource::Field(field) => {
            policy_snapshot::idempotency::Source::KeyField(field.clone())
        }
        IdempotencyKeySource::Header => policy_snapshot::idempotency::Source::KeyHeader(true),
    };
    Ok(Some(policy_snapshot::Idempotency {
        source: Some(source),
        window_ms: milliseconds(idempotency.window.value, PolicyField::IdempotencyWindow)?,
        scope: idempotency.scope.value.as_str().to_owned(),
        max_cached_result_bytes: idempotency.max_cached_result_bytes.value.bytes(),
    }))
}

fn retry(policy: &EffectiveOpPolicy) -> Result<policy_snapshot::Retry, UnrepresentableDuration> {
    Ok(policy_snapshot::Retry {
        max_attempts: policy.retry.max_attempts.value,
        backoff: Some(policy_snapshot::Backoff {
            initial_ms: milliseconds(
                policy.retry.backoff.initial.value,
                PolicyField::RetryBackoffInitial,
            )?,
            multiplier: policy.retry.backoff.multiplier.value,
            max_ms: milliseconds(policy.retry.backoff.max.value, PolicyField::RetryBackoffMax)?,
            jitter: policy.retry.backoff.jitter.value.into(),
        }),
        retry_on: policy
            .retry
            .retry_on
            .value
            .iter()
            .map(|retry_on| (*retry_on).into())
            .collect(),
        prefer_different_responder: policy.retry.prefer_different_responder.value,
    })
}

fn group_selection(policy: &EffectiveOpPolicy) -> policy_snapshot::GroupSelection {
    policy_snapshot::GroupSelection {
        prefer_instance_labels: policy
            .group_selection
            .prefer_instance_labels
            .value
            .iter()
            .cloned()
            .collect(),
        prefer_instance_wait_ms: if policy
            .group_selection
            .prefer_instance_labels
            .value
            .is_empty()
        {
            0
        } else {
            u64::try_from(
                policy
                    .group_selection
                    .prefer_instance_wait
                    .value
                    .as_duration()
                    .as_millis(),
            )
            .unwrap_or(u64::MAX)
        },
        mode: policy.group_selection.mode.value.into(),
        preferred: policy
            .group_selection
            .preferred
            .value
            .iter()
            .map(ToString::to_string)
            .collect(),
        target: policy
            .group_selection
            .target
            .value
            .as_ref()
            .map(|target| target.as_str().to_owned()),
    }
}

fn collect(policy: &EffectiveOpPolicy) -> policy_snapshot::Collect {
    policy_snapshot::Collect {
        policy: policy.collect.policy.value.into(),
        quorum: policy.collect.quorum.value.unwrap_or_default(),
    }
}

fn stream(
    policy: &EffectiveOpPolicy,
    exchange_pattern: ExchangePattern,
) -> Result<Option<policy_snapshot::Stream>, UnrepresentableDuration> {
    if exchange_pattern == ExchangePattern::RequestResponse {
        return Ok(None);
    }
    Ok(Some(policy_snapshot::Stream {
        window_items: policy.stream.window_items.value,
        window_bytes: policy.stream.window_bytes.value.bytes(),
        max_item_bytes: policy.stream.max_item_bytes.value.bytes(),
        max_items: policy.stream.max_items.value,
        idle_timeout_ms: milliseconds(
            policy.stream.idle_timeout.value,
            PolicyField::StreamIdleTimeout,
        )?,
        validate_items: policy.stream.validate_items.value,
    }))
}

fn quotas(quotas: &[Quota]) -> Result<Vec<policy_snapshot::Quota>, UnrepresentableDuration> {
    quotas
        .iter()
        .map(|quota| {
            Ok(policy_snapshot::Quota {
                name: quota.name.clone(),
                kind: quota.kind,
                key: quota.key.clone(),
                rate_per_second: quota.rate_per_second.unwrap_or_default(),
                burst: quota.burst.unwrap_or_default(),
                max_in_flight: quota.max_in_flight.unwrap_or_default(),
                mode: quota.mode,
            })
        })
        .collect()
}

fn group_limits(policy: &EffectiveOpPolicy) -> policy_snapshot::GroupLimits {
    policy_snapshot::GroupLimits {
        default_limit: policy.group_max_in_flight.default_limit.value,
        per_group: policy
            .group_max_in_flight
            .per_group
            .iter()
            .map(|(group, limit)| (group.to_string(), limit.value))
            .collect::<HashMap<_, _>>(),
    }
}

#[cfg(test)]
#[path = "policy_snapshot_test.rs"]
mod policy_snapshot_test;
