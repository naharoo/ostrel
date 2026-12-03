use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_config::{
    ByteSize, CelExpression, CollectPolicy, Delivery, Dispatch, GroupSelectionMode, Jitter,
    JsonUnknownFields, RetryOn,
};
use ostrel_proto::identifiers::GroupName;
use ostrel_proto::ostrel::Quota;

use super::layer::PolicyLayer;
use super::{PolicyField, SourceLayer, Sourced};

/// The Op Policy of an op after every layer has been merged: each field holds its value and the layer that
/// supplied it. `None` in an optional field means "none" or "unlimited", as the field documents.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveOpPolicy {
    pub dispatch: Sourced<Dispatch>,
    pub delivery: Sourced<Delivery>,
    pub timeout: Sourced<Duration>,
    /// `None`: no per-attempt timeout.
    pub attempt_timeout: Sourced<Option<Duration>>,
    pub wait_for_responder: Sourced<Duration>,
    pub idempotency: EffectiveIdempotency,
    pub retry: EffectiveRetry,
    pub max_redeliveries: Sourced<u32>,
    /// Message type names of the declared errors.
    pub errors: Sourced<Vec<String>>,
    pub authz: EffectiveAuthz,
    /// Visibility labels.
    pub expose: Sourced<Vec<String>>,
    pub group_selection: EffectiveGroupSelection,
    pub collect: EffectiveCollect,
    pub stream: EffectiveStream,
    /// `None`: no progress requirement.
    pub progress_interval: Sourced<Option<Duration>>,
    /// The op's own quotas as declared; cluster `quotas` apply separately.
    pub quotas: Sourced<Vec<Quota>>,
    pub max_request_bytes: Sourced<ByteSize>,
    pub max_response_bytes: Sourced<ByteSize>,
    pub group_max_in_flight: GroupLimits,
    pub result_retention: Sourced<Duration>,
    pub encrypt_payloads: Sourced<bool>,
    pub inspectable: Sourced<bool>,
    pub log_payloads: Sourced<bool>,
    pub json_unknown_fields: Sourced<JsonUnknownFields>,
    pub forward_token: Sourced<bool>,
}

/// Where the idempotency key of a call comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyKeySource {
    /// The dotted path of a request field.
    Field(String),
    /// The caller's call header.
    Header,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveIdempotency {
    /// `None`: the op is not idempotent.
    pub key_source: Sourced<Option<IdempotencyKeySource>>,
    pub window: Sourced<Duration>,
    pub scope: Sourced<CelExpression>,
    pub max_cached_result_bytes: Sourced<ByteSize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveRetry {
    /// Total attempts including the first.
    pub max_attempts: Sourced<u32>,
    pub backoff: EffectiveBackoff,
    pub retry_on: Sourced<Vec<RetryOn>>,
    pub prefer_different_responder: Sourced<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveBackoff {
    pub initial: Sourced<Duration>,
    pub multiplier: Sourced<f64>,
    pub max: Sourced<Duration>,
    pub jitter: Sourced<Jitter>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveAuthz {
    pub call: Sourced<CelExpression>,
    pub serve: Sourced<CelExpression>,
    pub cancel: Sourced<CelExpression>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveGroupSelection {
    pub mode: Sourced<GroupSelectionMode>,
    pub preferred: Sourced<Vec<GroupName>>,
    /// `None`: no target expression.
    pub target: Sourced<Option<CelExpression>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveCollect {
    pub policy: Sourced<CollectPolicy>,
    pub quorum: Sourced<Option<u32>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveStream {
    pub window_items: Sourced<u32>,
    pub window_bytes: Sourced<ByteSize>,
    pub max_item_bytes: Sourced<ByteSize>,
    /// `None`: unlimited.
    pub max_items: Sourced<Option<u64>>,
    pub idle_timeout: Sourced<Duration>,
    pub validate_items: Sourced<bool>,
}

/// `group_max_in_flight` of an op. The group of a call is not always known at admission, so the limit is
/// looked up per group when an invocation is claimed.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupLimits {
    /// The limit of every group without an override; `None`: unlimited.
    pub default_limit: Sourced<Option<u32>>,
    pub per_group: BTreeMap<GroupName, Sourced<u32>>,
}

impl EffectiveOpPolicy {
    /// The layer that supplied each field, in [`PolicyField::ALL`] order. Per-group limits carry their own
    /// sources in [`GroupLimits::per_group`].
    pub fn field_sources(&self) -> Vec<(PolicyField, SourceLayer)> {
        PolicyField::ALL
            .iter()
            .map(|&field| (field, self.source_of(field)))
            .collect()
    }

    fn source_of(&self, field: PolicyField) -> SourceLayer {
        match field {
            PolicyField::Dispatch => self.dispatch.source,
            PolicyField::Delivery => self.delivery.source,
            PolicyField::Timeout => self.timeout.source,
            PolicyField::AttemptTimeout => self.attempt_timeout.source,
            PolicyField::WaitForResponder => self.wait_for_responder.source,
            PolicyField::IdempotencyKeySource => self.idempotency.key_source.source,
            PolicyField::IdempotencyWindow => self.idempotency.window.source,
            PolicyField::IdempotencyScope => self.idempotency.scope.source,
            PolicyField::IdempotencyMaxCachedResultBytes => {
                self.idempotency.max_cached_result_bytes.source
            }
            PolicyField::RetryMaxAttempts => self.retry.max_attempts.source,
            PolicyField::RetryBackoffInitial => self.retry.backoff.initial.source,
            PolicyField::RetryBackoffMultiplier => self.retry.backoff.multiplier.source,
            PolicyField::RetryBackoffMax => self.retry.backoff.max.source,
            PolicyField::RetryBackoffJitter => self.retry.backoff.jitter.source,
            PolicyField::RetryRetryOn => self.retry.retry_on.source,
            PolicyField::RetryPreferDifferentResponder => {
                self.retry.prefer_different_responder.source
            }
            PolicyField::MaxRedeliveries => self.max_redeliveries.source,
            PolicyField::Errors => self.errors.source,
            PolicyField::AuthzCall => self.authz.call.source,
            PolicyField::AuthzServe => self.authz.serve.source,
            PolicyField::AuthzCancel => self.authz.cancel.source,
            PolicyField::Expose => self.expose.source,
            PolicyField::GroupSelectionMode => self.group_selection.mode.source,
            PolicyField::GroupSelectionPreferred => self.group_selection.preferred.source,
            PolicyField::GroupSelectionTarget => self.group_selection.target.source,
            PolicyField::CollectPolicy => self.collect.policy.source,
            PolicyField::CollectQuorum => self.collect.quorum.source,
            PolicyField::StreamWindowItems => self.stream.window_items.source,
            PolicyField::StreamWindowBytes => self.stream.window_bytes.source,
            PolicyField::StreamMaxItemBytes => self.stream.max_item_bytes.source,
            PolicyField::StreamMaxItems => self.stream.max_items.source,
            PolicyField::StreamIdleTimeout => self.stream.idle_timeout.source,
            PolicyField::StreamValidateItems => self.stream.validate_items.source,
            PolicyField::ProgressInterval => self.progress_interval.source,
            PolicyField::Quotas => self.quotas.source,
            PolicyField::MaxRequestBytes => self.max_request_bytes.source,
            PolicyField::MaxResponseBytes => self.max_response_bytes.source,
            PolicyField::GroupMaxInFlight => self.group_max_in_flight.default_limit.source,
            PolicyField::ResultRetention => self.result_retention.source,
            PolicyField::EncryptPayloads => self.encrypt_payloads.source,
            PolicyField::Inspectable => self.inspectable.source,
            PolicyField::LogPayloads => self.log_payloads.source,
            PolicyField::JsonUnknownFields => self.json_unknown_fields.source,
            PolicyField::ForwardToken => self.forward_token.source,
        }
    }

    /// Merges a higher layer over this policy: every field the layer sets replaces the current value and
    /// records the layer as its source. Repeated fields count as set only when non-empty.
    pub(crate) fn overlay(&mut self, layer: PolicyLayer) {
        let source = layer.source;
        let set = Overlay(source);
        set.value(&mut self.dispatch, layer.dispatch);
        set.value(&mut self.delivery, layer.delivery);
        set.value(&mut self.timeout, layer.timeout);
        set.optional(&mut self.attempt_timeout, layer.attempt_timeout);
        set.value(&mut self.wait_for_responder, layer.wait_for_responder);
        set.optional(
            &mut self.idempotency.key_source,
            layer.idempotency_key_source,
        );
        set.value(&mut self.idempotency.window, layer.idempotency_window);
        set.value(&mut self.idempotency.scope, layer.idempotency_scope);
        set.value(
            &mut self.idempotency.max_cached_result_bytes,
            layer.idempotency_max_cached_result_bytes,
        );
        set.value(&mut self.retry.max_attempts, layer.retry_max_attempts);
        set.value(&mut self.retry.backoff.initial, layer.retry_backoff_initial);
        set.value(
            &mut self.retry.backoff.multiplier,
            layer.retry_backoff_multiplier,
        );
        set.value(&mut self.retry.backoff.max, layer.retry_backoff_max);
        set.value(&mut self.retry.backoff.jitter, layer.retry_backoff_jitter);
        set.list(&mut self.retry.retry_on, layer.retry_on);
        set.value(
            &mut self.retry.prefer_different_responder,
            layer.retry_prefer_different_responder,
        );
        set.value(&mut self.max_redeliveries, layer.max_redeliveries);
        set.list(&mut self.errors, layer.errors);
        set.value(&mut self.authz.call, layer.authz_call);
        set.value(&mut self.authz.serve, layer.authz_serve);
        set.value(&mut self.authz.cancel, layer.authz_cancel);
        set.list(&mut self.expose, layer.expose);
        set.value(&mut self.group_selection.mode, layer.group_selection_mode);
        set.list(
            &mut self.group_selection.preferred,
            layer.group_selection_preferred,
        );
        set.optional(
            &mut self.group_selection.target,
            layer.group_selection_target,
        );
        set.value(&mut self.collect.policy, layer.collect_policy);
        set.optional(&mut self.collect.quorum, layer.collect_quorum);
        set.value(&mut self.stream.window_items, layer.stream_window_items);
        set.value(&mut self.stream.window_bytes, layer.stream_window_bytes);
        set.value(&mut self.stream.max_item_bytes, layer.stream_max_item_bytes);
        set.optional(&mut self.stream.max_items, layer.stream_max_items);
        set.value(&mut self.stream.idle_timeout, layer.stream_idle_timeout);
        set.value(&mut self.stream.validate_items, layer.stream_validate_items);
        set.optional(&mut self.progress_interval, layer.progress_interval);
        set.list(&mut self.quotas, layer.quotas);
        set.value(&mut self.max_request_bytes, layer.max_request_bytes);
        set.value(&mut self.max_response_bytes, layer.max_response_bytes);
        set.optional(
            &mut self.group_max_in_flight.default_limit,
            layer.group_max_in_flight,
        );
        set.value(&mut self.result_retention, layer.result_retention);
        set.value(&mut self.encrypt_payloads, layer.encrypt_payloads);
        set.value(&mut self.inspectable, layer.inspectable);
        set.value(&mut self.log_payloads, layer.log_payloads);
        set.value(&mut self.json_unknown_fields, layer.json_unknown_fields);
        set.value(&mut self.forward_token, layer.forward_token);
    }
}

#[derive(Clone, Copy)]
struct Overlay(SourceLayer);

impl Overlay {
    fn value<T>(self, target: &mut Sourced<T>, present: Option<T>) {
        if let Some(value) = present {
            *target = Sourced::new(value, self.0);
        }
    }

    fn optional<T>(self, target: &mut Sourced<Option<T>>, present: Option<T>) {
        self.value(target, present.map(Some));
    }

    fn list<T>(self, target: &mut Sourced<Vec<T>>, entries: Vec<T>) {
        self.value(target, (!entries.is_empty()).then_some(entries));
    }
}

#[cfg(test)]
#[path = "effective_test.rs"]
mod effective_test;
