use ostrel_config::{
    AuthzDefaults, ByteSize, CelExpression, ConfigDuration, DurationError, OpPolicyDefaults,
    parse_duration,
};
use ostrel_gateway_proto::identifiers::{GroupName, GroupNameError};
use ostrel_gateway_proto::ostrel::{
    self as proto, Delivery, Dispatch, Jitter, JsonUnknownFields, RetryOn, collect,
    group_selection, idempotency,
};

use super::non_empty::NonEmpty;
use super::{IdempotencyKeySource, PolicyField, SourceLayer};

/// The Op Policy fields one layer sets; `None` and empty lists are fields it leaves to lower layers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PolicyLayer {
    pub(crate) source: SourceLayer,
    pub(crate) dispatch: Option<Dispatch>,
    pub(crate) delivery: Option<Delivery>,
    pub(crate) timeout: Option<ConfigDuration>,
    pub(crate) attempt_timeout: Option<ConfigDuration>,
    pub(crate) wait_for_responder: Option<ConfigDuration>,
    pub(crate) idempotency_key_source: Option<IdempotencyKeySource>,
    pub(crate) idempotency_window: Option<ConfigDuration>,
    pub(crate) idempotency_scope: Option<CelExpression>,
    pub(crate) idempotency_max_cached_result_bytes: Option<ByteSize>,
    pub(crate) retry_max_attempts: Option<u32>,
    pub(crate) retry_backoff_initial: Option<ConfigDuration>,
    pub(crate) retry_backoff_multiplier: Option<f64>,
    pub(crate) retry_backoff_max: Option<ConfigDuration>,
    pub(crate) retry_backoff_jitter: Option<Jitter>,
    pub(crate) retry_on: Vec<RetryOn>,
    pub(crate) retry_prefer_different_responder: Option<bool>,
    pub(crate) max_redeliveries: Option<u32>,
    pub(crate) errors: Vec<String>,
    pub(crate) authz_call: Option<CelExpression>,
    pub(crate) authz_serve: Option<CelExpression>,
    pub(crate) authz_cancel: Option<CelExpression>,
    pub(crate) expose: Vec<String>,
    pub(crate) group_selection_mode: Option<group_selection::Mode>,
    pub(crate) group_selection_preferred: Vec<GroupName>,
    pub(crate) group_selection_target: Option<CelExpression>,
    /// The labels by name, in name order; empty for none.
    pub(crate) group_selection_prefer_labels: Vec<(String, String)>,
    pub(crate) group_selection_prefer_wait: Option<ConfigDuration>,
    pub(crate) collect_policy: Option<collect::Policy>,
    pub(crate) collect_quorum: Option<u32>,
    pub(crate) stream_window_items: Option<u32>,
    pub(crate) stream_window_bytes: Option<ByteSize>,
    pub(crate) stream_max_item_bytes: Option<ByteSize>,
    pub(crate) stream_max_items: Option<u64>,
    pub(crate) stream_idle_timeout: Option<ConfigDuration>,
    pub(crate) stream_validate_items: Option<bool>,
    pub(crate) progress_interval: Option<ConfigDuration>,
    pub(crate) quotas: Vec<proto::Quota>,
    pub(crate) max_request_bytes: Option<ByteSize>,
    pub(crate) max_response_bytes: Option<ByteSize>,
    pub(crate) group_max_in_flight: Option<u32>,
    pub(crate) result_retention: Option<ConfigDuration>,
    pub(crate) encrypt_payloads: Option<bool>,
    pub(crate) inspectable: Option<bool>,
    pub(crate) log_payloads: Option<bool>,
    pub(crate) json_unknown_fields: Option<JsonUnknownFields>,
    pub(crate) forward_token: Option<bool>,
}

/// Options of one or more layers that cannot be read into an Op Policy.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("invalid Op Policy options: {problems}")]
pub struct InvalidOptions {
    problems: NonEmpty<OptionError>,
}

impl InvalidOptions {
    /// Never empty, in the order the problems were found.
    pub fn problems(&self) -> &[OptionError] {
        self.problems.as_slice()
    }

    /// The problems of this layer followed by those of a higher layer.
    pub(crate) fn followed_by(self, higher: Self) -> Self {
        Self {
            problems: self.problems.concat(higher.problems),
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{field} (from {layer}): {kind}")]
pub struct OptionError {
    pub layer: SourceLayer,
    pub field: PolicyField,
    pub kind: OptionErrorKind,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum OptionErrorKind {
    #[error("`{text}` is not a duration")]
    InvalidDuration {
        text: String,
        #[source]
        source: DurationError,
    },
    #[error("{value} is not a value of the enum")]
    UnknownEnumValue { value: i32 },
    #[error("an entry is `*_UNSPECIFIED`")]
    UnspecifiedListEntry,
    #[error("`key_header: false` selects no idempotency key; omit `idempotency.source` instead")]
    KeyHeaderFalse,
    #[error("the instance label `{name}={value}` has an empty name or value")]
    EmptyInstanceLabel { name: String, value: String },
    #[error("`{text}` is not a group name")]
    InvalidGroupName {
        text: String,
        #[source]
        source: GroupNameError,
    },
}

impl PolicyLayer {
    pub(crate) fn empty(source: SourceLayer) -> Self {
        Self {
            source,
            dispatch: None,
            delivery: None,
            timeout: None,
            attempt_timeout: None,
            wait_for_responder: None,
            idempotency_key_source: None,
            idempotency_window: None,
            idempotency_scope: None,
            idempotency_max_cached_result_bytes: None,
            retry_max_attempts: None,
            retry_backoff_initial: None,
            retry_backoff_multiplier: None,
            retry_backoff_max: None,
            retry_backoff_jitter: None,
            retry_on: Vec::new(),
            retry_prefer_different_responder: None,
            max_redeliveries: None,
            errors: Vec::new(),
            authz_call: None,
            authz_serve: None,
            authz_cancel: None,
            expose: Vec::new(),
            group_selection_mode: None,
            group_selection_preferred: Vec::new(),
            group_selection_target: None,
            group_selection_prefer_labels: Vec::new(),
            group_selection_prefer_wait: None,
            collect_policy: None,
            collect_quorum: None,
            stream_window_items: None,
            stream_window_bytes: None,
            stream_max_item_bytes: None,
            stream_max_items: None,
            stream_idle_timeout: None,
            stream_validate_items: None,
            progress_interval: None,
            quotas: Vec::new(),
            max_request_bytes: None,
            max_response_bytes: None,
            group_max_in_flight: None,
            result_retention: None,
            encrypt_payloads: None,
            inspectable: None,
            log_payloads: None,
            json_unknown_fields: None,
            forward_token: None,
        }
    }

    /// Reads `(ostrel.service_defaults)` or `(ostrel.op)` options. Every problem is reported, not only the
    /// first.
    pub(crate) fn from_op_options(
        options: &proto::OpOptions,
        source: SourceLayer,
    ) -> Result<Self, InvalidOptions> {
        let mut reader = OptionReader::new(source);
        let idempotency = options.idempotency.clone().unwrap_or_default();
        let retry = options.retry.clone().unwrap_or_default();
        let backoff = retry.backoff.unwrap_or_default();
        let authz = options.authz.clone().unwrap_or_default();
        let group_selection = options.group_selection.clone().unwrap_or_default();
        let collect = options.collect.unwrap_or_default();
        let stream = options.stream.clone().unwrap_or_default();

        let layer = Self {
            source,
            dispatch: reader.enumeration(PolicyField::Dispatch, options.dispatch),
            delivery: reader.enumeration(PolicyField::Delivery, options.delivery),
            timeout: reader.duration(PolicyField::Timeout, options.timeout.as_deref()),
            attempt_timeout: reader.duration(
                PolicyField::AttemptTimeout,
                options.attempt_timeout.as_deref(),
            ),
            wait_for_responder: reader.duration(
                PolicyField::WaitForResponder,
                options.wait_for_responder.as_deref(),
            ),
            idempotency_key_source: reader.key_source(idempotency.source),
            idempotency_window: reader.duration(
                PolicyField::IdempotencyWindow,
                idempotency.window.as_deref(),
            ),
            idempotency_scope: idempotency.scope.map(CelExpression::new),
            idempotency_max_cached_result_bytes: idempotency
                .max_cached_result_bytes
                .map(ByteSize::from_bytes),
            retry_max_attempts: retry.max_attempts,
            retry_backoff_initial: reader
                .duration(PolicyField::RetryBackoffInitial, backoff.initial.as_deref()),
            retry_backoff_multiplier: backoff.multiplier,
            retry_backoff_max: reader
                .duration(PolicyField::RetryBackoffMax, backoff.max.as_deref()),
            retry_backoff_jitter: reader
                .enumeration(PolicyField::RetryBackoffJitter, backoff.jitter),
            retry_on: reader.retry_on(&retry.retry_on),
            retry_prefer_different_responder: retry.prefer_different_responder,
            max_redeliveries: options.max_redeliveries,
            errors: options.errors.clone(),
            authz_call: authz.call.map(CelExpression::new),
            authz_serve: authz.serve.map(CelExpression::new),
            authz_cancel: authz.cancel.map(CelExpression::new),
            expose: options.expose.clone(),
            group_selection_mode: reader
                .enumeration(PolicyField::GroupSelectionMode, group_selection.mode),
            group_selection_preferred: reader.group_names(&group_selection.preferred),
            group_selection_target: group_selection.target.map(CelExpression::new),
            group_selection_prefer_labels: reader
                .instance_labels(group_selection.prefer_instance_labels),
            group_selection_prefer_wait: reader.duration(
                PolicyField::GroupSelectionPreferInstanceWait,
                group_selection.prefer_instance_wait.as_deref(),
            ),
            collect_policy: reader.enumeration(PolicyField::CollectPolicy, collect.policy),
            collect_quorum: collect.quorum,
            stream_window_items: stream.window_items,
            stream_window_bytes: stream.window_bytes.map(ByteSize::from_bytes),
            stream_max_item_bytes: stream.max_item_bytes.map(ByteSize::from_bytes),
            stream_max_items: stream.max_items,
            stream_idle_timeout: reader.duration(
                PolicyField::StreamIdleTimeout,
                stream.idle_timeout.as_deref(),
            ),
            stream_validate_items: stream.validate_items,
            progress_interval: reader.duration(
                PolicyField::ProgressInterval,
                options.progress_interval.as_deref(),
            ),
            quotas: options.quotas.clone(),
            max_request_bytes: options.max_request_bytes.map(ByteSize::from_bytes),
            max_response_bytes: options.max_response_bytes.map(ByteSize::from_bytes),
            group_max_in_flight: options.group_max_in_flight,
            result_retention: reader.duration(
                PolicyField::ResultRetention,
                options.result_retention.as_deref(),
            ),
            encrypt_payloads: options.encrypt_payloads,
            inspectable: options.inspectable,
            log_payloads: options.log_payloads,
            json_unknown_fields: reader
                .enumeration(PolicyField::JsonUnknownFields, options.json_unknown_fields),
            forward_token: options.forward_token,
        };
        reader.finish(layer)
    }

    /// Reads the cluster layer: `defaults.op_policy`, plus each `auth.authz` rule that differs from the
    /// built-in rule (an unchanged rule stays attributed to the built-in layer). The idempotency key source,
    /// `errors` and `quotas` belong to a contract's op and have no cluster default.
    pub(crate) fn from_cluster_defaults(
        defaults: &OpPolicyDefaults,
        authz: &AuthzDefaults,
    ) -> Self {
        let builtin_authz = AuthzDefaults::default();
        let changed =
            |rule: &CelExpression, builtin: &CelExpression| (rule != builtin).then(|| rule.clone());
        Self {
            source: SourceLayer::Cluster,
            dispatch: defaults.dispatch,
            delivery: defaults.delivery,
            timeout: defaults.timeout,
            attempt_timeout: defaults.attempt_timeout,
            wait_for_responder: defaults.wait_for_responder,
            idempotency_key_source: None,
            idempotency_window: defaults.idempotency.window,
            idempotency_scope: defaults.idempotency.scope.clone(),
            idempotency_max_cached_result_bytes: defaults.idempotency.max_cached_result_bytes,
            retry_max_attempts: defaults.retry.max_attempts,
            retry_backoff_initial: defaults.retry.backoff.initial,
            retry_backoff_multiplier: defaults.retry.backoff.multiplier,
            retry_backoff_max: defaults.retry.backoff.max,
            retry_backoff_jitter: defaults.retry.backoff.jitter,
            retry_on: defaults.retry.retry_on.clone(),
            retry_prefer_different_responder: defaults.retry.prefer_different_responder,
            max_redeliveries: defaults.max_redeliveries,
            errors: Vec::new(),
            authz_call: changed(&authz.default_call, &builtin_authz.default_call),
            authz_serve: changed(&authz.default_serve, &builtin_authz.default_serve),
            authz_cancel: changed(&authz.default_cancel, &builtin_authz.default_cancel),
            expose: defaults.expose.clone(),
            group_selection_mode: defaults.group_selection.mode,
            group_selection_preferred: defaults.group_selection.preferred.clone(),
            group_selection_target: defaults.group_selection.target.clone(),
            group_selection_prefer_labels: defaults
                .group_selection
                .prefer_instance_labels
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            group_selection_prefer_wait: defaults.group_selection.prefer_instance_wait,
            collect_policy: defaults.collect.policy,
            collect_quorum: defaults.collect.quorum,
            stream_window_items: defaults.stream.window_items,
            stream_window_bytes: defaults.stream.window_bytes,
            stream_max_item_bytes: defaults.stream.max_item_bytes,
            stream_max_items: defaults.stream.max_items,
            stream_idle_timeout: defaults.stream.idle_timeout,
            stream_validate_items: defaults.stream.validate_items,
            progress_interval: defaults.progress_interval,
            quotas: Vec::new(),
            max_request_bytes: defaults.max_request_bytes,
            max_response_bytes: defaults.max_response_bytes,
            group_max_in_flight: defaults.group_max_in_flight,
            result_retention: defaults.result_retention,
            encrypt_payloads: defaults.encrypt_payloads,
            inspectable: defaults.inspectable,
            log_payloads: defaults.log_payloads,
            json_unknown_fields: defaults.json_unknown_fields,
            forward_token: defaults.forward_token,
        }
    }
}

/// Reads option values of one layer, collecting every problem instead of stopping at the first.
struct OptionReader {
    layer: SourceLayer,
    problems: Vec<OptionError>,
}

impl OptionReader {
    fn new(layer: SourceLayer) -> Self {
        Self {
            layer,
            problems: Vec::new(),
        }
    }

    fn report(&mut self, field: PolicyField, kind: OptionErrorKind) {
        self.problems.push(OptionError {
            layer: self.layer,
            field,
            kind,
        });
    }

    fn finish(self, layer: PolicyLayer) -> Result<PolicyLayer, InvalidOptions> {
        NonEmpty::new(self.problems).map_or(Ok(layer), |problems| Err(InvalidOptions { problems }))
    }

    fn duration(&mut self, field: PolicyField, text: Option<&str>) -> Option<ConfigDuration> {
        let text = text?;
        match parse_duration(text) {
            Ok(duration) => Some(duration),
            Err(source) => {
                self.report(
                    field,
                    OptionErrorKind::InvalidDuration {
                        text: text.to_owned(),
                        source,
                    },
                );
                None
            }
        }
    }

    fn enumeration<T: TryFrom<i32> + Default + PartialEq>(
        &mut self,
        field: PolicyField,
        number: i32,
    ) -> Option<T> {
        match specified(number) {
            Ok(value) => value,
            Err(value) => {
                self.report(field, OptionErrorKind::UnknownEnumValue { value });
                None
            }
        }
    }

    fn retry_on(&mut self, numbers: &[i32]) -> Vec<RetryOn> {
        let mut conditions = Vec::with_capacity(numbers.len());
        for &number in numbers {
            match specified(number) {
                Ok(Some(condition)) => conditions.push(condition),
                Ok(None) => self.report(
                    PolicyField::RetryRetryOn,
                    OptionErrorKind::UnspecifiedListEntry,
                ),
                Err(value) => self.report(
                    PolicyField::RetryRetryOn,
                    OptionErrorKind::UnknownEnumValue { value },
                ),
            }
        }
        conditions
    }

    fn key_source(&mut self, source: Option<idempotency::Source>) -> Option<IdempotencyKeySource> {
        match source? {
            idempotency::Source::KeyField(path) => Some(IdempotencyKeySource::Field(path)),
            idempotency::Source::KeyHeader(true) => Some(IdempotencyKeySource::Header),
            idempotency::Source::KeyHeader(false) => {
                self.report(
                    PolicyField::IdempotencyKeySource,
                    OptionErrorKind::KeyHeaderFalse,
                );
                None
            }
        }
    }

    /// The labels by name, in name order; a label with an empty name or value is reported and left out.
    fn instance_labels(
        &mut self,
        labels: std::collections::HashMap<String, String>,
    ) -> Vec<(String, String)> {
        let mut named: Vec<(String, String)> = labels.into_iter().collect();
        named.sort();
        named.retain(|(name, value)| {
            let empty = name.is_empty() || value.is_empty();
            if empty {
                self.report(
                    PolicyField::GroupSelectionPreferInstanceLabels,
                    OptionErrorKind::EmptyInstanceLabel {
                        name: name.clone(),
                        value: value.clone(),
                    },
                );
            }
            !empty
        });
        named
    }

    fn group_names(&mut self, texts: &[String]) -> Vec<GroupName> {
        let mut groups = Vec::with_capacity(texts.len());
        for text in texts {
            match text.parse() {
                Ok(group) => groups.push(group),
                Err(source) => self.report(
                    PolicyField::GroupSelectionPreferred,
                    OptionErrorKind::InvalidGroupName {
                        text: text.clone(),
                        source,
                    },
                ),
            }
        }
        groups
    }
}

/// Reads a protobuf enum field. Its zero value (`*_UNSPECIFIED`) means the field is unset and reads as
/// `None`; a number the enum does not define is returned as the error.
fn specified<T: TryFrom<i32> + Default + PartialEq>(number: i32) -> Result<Option<T>, i32> {
    match T::try_from(number) {
        Ok(value) => Ok((value != T::default()).then_some(value)),
        Err(_undefined) => Err(number),
    }
}

#[cfg(test)]
#[path = "layer_test.rs"]
mod layer_test;
