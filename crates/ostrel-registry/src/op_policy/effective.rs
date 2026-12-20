use std::collections::BTreeMap;

use ostrel_config::{ByteSize, CelExpression, ConfigDuration};
use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::{
    Delivery, Dispatch, Jitter, JsonUnknownFields, Quota, RetryOn, collect, group_selection,
};

use super::layer::PolicyLayer;
use super::{PolicyField, SourceLayer, Sourced};

/// The Op Policy of an op after every layer has been merged: each field holds its value and the layer that
/// supplied it. `None` in an optional field means "none" or "unlimited", as the field documents.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveOpPolicy {
    pub dispatch: Sourced<Dispatch>,
    pub delivery: Sourced<Delivery>,
    pub timeout: Sourced<ConfigDuration>,
    /// `None`: no per-attempt timeout.
    pub attempt_timeout: Sourced<Option<ConfigDuration>>,
    pub wait_for_responder: Sourced<ConfigDuration>,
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
    pub progress_interval: Sourced<Option<ConfigDuration>>,
    /// The op's own quotas as declared; cluster `quotas` apply separately.
    pub quotas: Sourced<Vec<Quota>>,
    pub max_request_bytes: Sourced<ByteSize>,
    pub max_response_bytes: Sourced<ByteSize>,
    pub group_max_in_flight: GroupLimits,
    pub result_retention: Sourced<ConfigDuration>,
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
    pub window: Sourced<ConfigDuration>,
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
    pub initial: Sourced<ConfigDuration>,
    pub multiplier: Sourced<f64>,
    pub max: Sourced<ConfigDuration>,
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
    pub mode: Sourced<group_selection::Mode>,
    pub preferred: Sourced<Vec<GroupName>>,
    /// `None`: no target expression.
    pub target: Sourced<Option<CelExpression>>,
    /// The instance labels a call prefers its claimer to carry, by name; none for no preference.
    pub prefer_instance_labels: Sourced<Vec<(String, String)>>,
    /// How long a registration without them is kept from the call.
    pub prefer_instance_wait: Sourced<ConfigDuration>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveCollect {
    pub policy: Sourced<collect::Policy>,
    pub quorum: Sourced<Option<u32>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveStream {
    pub window_items: Sourced<u32>,
    pub window_bytes: Sourced<ByteSize>,
    pub max_item_bytes: Sourced<ByteSize>,
    /// `None`: unlimited.
    pub max_items: Sourced<Option<u64>>,
    pub idle_timeout: Sourced<ConfigDuration>,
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
    /// The same policy for a streaming op: `retry.max_attempts` that the cluster or the service set is ignored, so
    /// that a cluster default above 1 does not invalidate every streaming op; only the op's own option may set it.
    #[must_use]
    pub fn for_a_stream(mut self) -> Self {
        if matches!(
            self.retry.max_attempts.source,
            SourceLayer::Cluster | SourceLayer::Service
        ) {
            self.retry.max_attempts = Sourced::new(1, SourceLayer::Builtin);
        }
        self
    }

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
            PolicyField::GroupSelectionPreferInstanceLabels => {
                self.group_selection.prefer_instance_labels.source
            }
            PolicyField::GroupSelectionPreferInstanceWait => {
                self.group_selection.prefer_instance_wait.source
            }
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
    #[expect(
        clippy::too_many_lines,
        reason = "one line per Op Policy field; destructuring the layer exhaustively in one place makes a field that is never overlaid a compile error"
    )]
    pub(crate) fn overlay(&mut self, layer: PolicyLayer) {
        let PolicyLayer {
            source,
            dispatch,
            delivery,
            timeout,
            attempt_timeout,
            wait_for_responder,
            idempotency_key_source,
            idempotency_window,
            idempotency_scope,
            idempotency_max_cached_result_bytes,
            retry_max_attempts,
            retry_backoff_initial,
            retry_backoff_multiplier,
            retry_backoff_max,
            retry_backoff_jitter,
            retry_on,
            retry_prefer_different_responder,
            max_redeliveries,
            errors,
            authz_call,
            authz_serve,
            authz_cancel,
            expose,
            group_selection_mode,
            group_selection_preferred,
            group_selection_target,
            group_selection_prefer_labels,
            group_selection_prefer_wait,
            collect_policy,
            collect_quorum,
            stream_window_items,
            stream_window_bytes,
            stream_max_item_bytes,
            stream_max_items,
            stream_idle_timeout,
            stream_validate_items,
            progress_interval,
            quotas,
            max_request_bytes,
            max_response_bytes,
            group_max_in_flight,
            result_retention,
            encrypt_payloads,
            inspectable,
            log_payloads,
            json_unknown_fields,
            forward_token,
        } = layer;
        let set = Overlay(source);
        set.value(&mut self.dispatch, dispatch);
        set.value(&mut self.delivery, delivery);
        set.value(&mut self.timeout, timeout);
        set.optional(&mut self.attempt_timeout, attempt_timeout);
        set.value(&mut self.wait_for_responder, wait_for_responder);
        set.optional(&mut self.idempotency.key_source, idempotency_key_source);
        set.value(&mut self.idempotency.window, idempotency_window);
        set.value(&mut self.idempotency.scope, idempotency_scope);
        set.value(
            &mut self.idempotency.max_cached_result_bytes,
            idempotency_max_cached_result_bytes,
        );
        set.value(&mut self.retry.max_attempts, retry_max_attempts);
        set.value(&mut self.retry.backoff.initial, retry_backoff_initial);
        set.value(&mut self.retry.backoff.multiplier, retry_backoff_multiplier);
        set.value(&mut self.retry.backoff.max, retry_backoff_max);
        set.value(&mut self.retry.backoff.jitter, retry_backoff_jitter);
        set.list(&mut self.retry.retry_on, retry_on);
        set.value(
            &mut self.retry.prefer_different_responder,
            retry_prefer_different_responder,
        );
        set.value(&mut self.max_redeliveries, max_redeliveries);
        set.list(&mut self.errors, errors);
        set.value(&mut self.authz.call, authz_call);
        set.value(&mut self.authz.serve, authz_serve);
        set.value(&mut self.authz.cancel, authz_cancel);
        set.list(&mut self.expose, expose);
        set.value(&mut self.group_selection.mode, group_selection_mode);
        set.list(
            &mut self.group_selection.preferred,
            group_selection_preferred,
        );
        set.optional(&mut self.group_selection.target, group_selection_target);
        set.list(
            &mut self.group_selection.prefer_instance_labels,
            group_selection_prefer_labels,
        );
        set.value(
            &mut self.group_selection.prefer_instance_wait,
            group_selection_prefer_wait,
        );
        set.value(&mut self.collect.policy, collect_policy);
        set.optional(&mut self.collect.quorum, collect_quorum);
        set.value(&mut self.stream.window_items, stream_window_items);
        set.value(&mut self.stream.window_bytes, stream_window_bytes);
        set.value(&mut self.stream.max_item_bytes, stream_max_item_bytes);
        set.optional(&mut self.stream.max_items, stream_max_items);
        set.value(&mut self.stream.idle_timeout, stream_idle_timeout);
        set.value(&mut self.stream.validate_items, stream_validate_items);
        set.optional(&mut self.progress_interval, progress_interval);
        set.list(&mut self.quotas, quotas);
        set.value(&mut self.max_request_bytes, max_request_bytes);
        set.value(&mut self.max_response_bytes, max_response_bytes);
        set.optional(
            &mut self.group_max_in_flight.default_limit,
            group_max_in_flight,
        );
        set.value(&mut self.result_retention, result_retention);
        set.value(&mut self.encrypt_payloads, encrypt_payloads);
        set.value(&mut self.inspectable, inspectable);
        set.value(&mut self.log_payloads, log_payloads);
        set.value(&mut self.json_unknown_fields, json_unknown_fields);
        set.value(&mut self.forward_token, forward_token);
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
