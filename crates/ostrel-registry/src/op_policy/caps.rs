use std::fmt;
use std::time::Duration;

use ostrel_config::{ByteSize, CapsConfig, format_duration};
use ostrel_proto::identifiers::GroupName;

use super::non_empty::NonEmpty;
use super::{EffectiveOpPolicy, PolicyField, SourceLayer, Sourced};

/// A hard upper bound from `caps` on an Op Policy field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cap {
    MaxTimeout,
    MaxAttemptTimeout,
    MaxWaitForResponder,
    MaxDedupWindow,
    MaxCachedResultBytes,
    MaxRetryAttempts,
    MaxRedeliveries,
    MaxStreamWindowItems,
    MaxStreamWindowBytes,
    MaxItemBytes,
    MaxIdleTimeout,
    MaxRequestBytes,
    MaxResponseBytes,
    MaxGroupMaxInFlight,
    MaxResultRetention,
}

impl Cap {
    /// Every cap on an Op Policy field, in the order of the fields they bound.
    pub const ALL: [Self; 15] = [
        Self::MaxTimeout,
        Self::MaxAttemptTimeout,
        Self::MaxWaitForResponder,
        Self::MaxDedupWindow,
        Self::MaxCachedResultBytes,
        Self::MaxRetryAttempts,
        Self::MaxRedeliveries,
        Self::MaxStreamWindowItems,
        Self::MaxStreamWindowBytes,
        Self::MaxItemBytes,
        Self::MaxIdleTimeout,
        Self::MaxRequestBytes,
        Self::MaxResponseBytes,
        Self::MaxGroupMaxInFlight,
        Self::MaxResultRetention,
    ];

    pub fn config_key(self) -> &'static str {
        match self {
            Self::MaxTimeout => "caps.max_timeout",
            Self::MaxAttemptTimeout => "caps.max_attempt_timeout",
            Self::MaxWaitForResponder => "caps.max_wait_for_responder",
            Self::MaxDedupWindow => "caps.max_dedup_window",
            Self::MaxCachedResultBytes => "caps.max_cached_result_bytes",
            Self::MaxRetryAttempts => "caps.max_retry_attempts",
            Self::MaxRedeliveries => "caps.max_redeliveries",
            Self::MaxStreamWindowItems => "caps.max_stream_window_items",
            Self::MaxStreamWindowBytes => "caps.max_stream_window_bytes",
            Self::MaxItemBytes => "caps.max_item_bytes",
            Self::MaxIdleTimeout => "caps.max_idle_timeout",
            Self::MaxRequestBytes => "caps.max_request_bytes",
            Self::MaxResponseBytes => "caps.max_response_bytes",
            Self::MaxGroupMaxInFlight => "caps.max_group_max_in_flight",
            Self::MaxResultRetention => "caps.max_result_retention",
        }
    }
}

impl fmt::Display for Cap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.config_key())
    }
}

/// A value bounded by a cap, in the unit of the field. Durations display in the canonical config form; one
/// with a sub-millisecond remainder, which no parsed value has, displays exactly (`1.500000001s`) rather
/// than rounded, so a message never shows a value equal to its cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitValue {
    Duration(Duration),
    Bytes(ByteSize),
    Count(u64),
}

impl From<Duration> for LimitValue {
    fn from(duration: Duration) -> Self {
        Self::Duration(duration)
    }
}

impl From<ByteSize> for LimitValue {
    fn from(size: ByteSize) -> Self {
        Self::Bytes(size)
    }
}

impl From<u32> for LimitValue {
    fn from(count: u32) -> Self {
        Self::Count(count.into())
    }
}

impl fmt::Display for LimitValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Duration(duration) => match format_duration(*duration) {
                Ok(text) => f.write_str(&text),
                Err(_) => write!(f, "{duration:?}"),
            },
            Self::Bytes(size) => write!(f, "{} bytes", size.bytes()),
            Self::Count(count) => write!(f, "{count}"),
        }
    }
}

/// A resolved value above its cap. Values are never clamped to a cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapViolation {
    pub field: PolicyField,
    /// The group of a per-group `group_max_in_flight` limit.
    pub group: Option<GroupName>,
    pub value: LimitValue,
    pub cap: Cap,
    pub cap_value: LimitValue,
    /// The layer that supplied the value.
    pub source: SourceLayer,
}

impl fmt::Display for CapViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.field)?;
        if let Some(group) = &self.group {
            write!(f, " for group {group}")?;
        }
        write!(
            f,
            " = {} (from {}) exceeds {} = {}",
            self.value, self.source, self.cap, self.cap_value
        )
    }
}

impl std::error::Error for CapViolation {}

/// An effective Op Policy with at least one value above its cap.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Op Policy exceeds its caps: {violations}")]
pub struct CapsExceeded {
    violations: NonEmpty<CapViolation>,
}

impl CapsExceeded {
    pub(crate) fn new(violations: NonEmpty<CapViolation>) -> Self {
        Self { violations }
    }

    /// Never empty, in [`Cap::ALL`] order.
    pub fn violations(&self) -> &[CapViolation] {
        self.violations.as_slice()
    }
}

/// Every value of `policy` above its cap in `caps`, in [`Cap::ALL`] order with per-group limits after the
/// default limit. "None" and "unlimited" values are bounded by no cap.
pub(crate) fn cap_violations(policy: &EffectiveOpPolicy, caps: &CapsConfig) -> Vec<CapViolation> {
    let [up_to_the_default_group_limit @ .., result_retention] = field_violations(policy, caps);
    let per_group = policy
        .group_max_in_flight
        .per_group
        .iter()
        .filter_map(|(group, limit)| group_limit_violation(group, limit, caps));
    up_to_the_default_group_limit
        .into_iter()
        .flatten()
        .chain(per_group)
        .chain(result_retention)
        .collect()
}

/// The violation of each capped field, in [`Cap::ALL`] order.
fn field_violations(policy: &EffectiveOpPolicy, caps: &CapsConfig) -> [Option<CapViolation>; 15] {
    [
        bounded(
            PolicyField::Timeout,
            &policy.timeout,
            Cap::MaxTimeout,
            caps.max_timeout,
        ),
        bounded_if_set(
            PolicyField::AttemptTimeout,
            &policy.attempt_timeout,
            Cap::MaxAttemptTimeout,
            caps.max_attempt_timeout(),
        ),
        bounded(
            PolicyField::WaitForResponder,
            &policy.wait_for_responder,
            Cap::MaxWaitForResponder,
            caps.max_wait_for_responder,
        ),
        bounded(
            PolicyField::IdempotencyWindow,
            &policy.idempotency.window,
            Cap::MaxDedupWindow,
            caps.max_dedup_window,
        ),
        bounded(
            PolicyField::IdempotencyMaxCachedResultBytes,
            &policy.idempotency.max_cached_result_bytes,
            Cap::MaxCachedResultBytes,
            caps.max_cached_result_bytes,
        ),
        bounded(
            PolicyField::RetryMaxAttempts,
            &policy.retry.max_attempts,
            Cap::MaxRetryAttempts,
            caps.max_retry_attempts,
        ),
        bounded(
            PolicyField::MaxRedeliveries,
            &policy.max_redeliveries,
            Cap::MaxRedeliveries,
            caps.max_redeliveries,
        ),
        bounded(
            PolicyField::StreamWindowItems,
            &policy.stream.window_items,
            Cap::MaxStreamWindowItems,
            caps.max_stream_window_items,
        ),
        bounded(
            PolicyField::StreamWindowBytes,
            &policy.stream.window_bytes,
            Cap::MaxStreamWindowBytes,
            caps.max_stream_window_bytes,
        ),
        bounded(
            PolicyField::StreamMaxItemBytes,
            &policy.stream.max_item_bytes,
            Cap::MaxItemBytes,
            caps.max_item_bytes,
        ),
        bounded(
            PolicyField::StreamIdleTimeout,
            &policy.stream.idle_timeout,
            Cap::MaxIdleTimeout,
            caps.max_idle_timeout,
        ),
        bounded(
            PolicyField::MaxRequestBytes,
            &policy.max_request_bytes,
            Cap::MaxRequestBytes,
            caps.max_request_bytes,
        ),
        bounded(
            PolicyField::MaxResponseBytes,
            &policy.max_response_bytes,
            Cap::MaxResponseBytes,
            caps.max_response_bytes,
        ),
        bounded_if_set(
            PolicyField::GroupMaxInFlight,
            &policy.group_max_in_flight.default_limit,
            Cap::MaxGroupMaxInFlight,
            caps.max_group_max_in_flight,
        ),
        bounded(
            PolicyField::ResultRetention,
            &policy.result_retention,
            Cap::MaxResultRetention,
            caps.max_result_retention,
        ),
    ]
}

/// The violation of a per-group `group_max_in_flight` limit, if it exceeds its cap.
pub(crate) fn group_limit_violation(
    group: &GroupName,
    limit: &Sourced<u32>,
    caps: &CapsConfig,
) -> Option<CapViolation> {
    bounded(
        PolicyField::GroupMaxInFlight,
        limit,
        Cap::MaxGroupMaxInFlight,
        caps.max_group_max_in_flight,
    )
    .map(|violation| CapViolation {
        group: Some(group.clone()),
        ..violation
    })
}

/// The violation of `value` if it is above `cap_value`. Both share one type, so a value is never compared
/// with a cap of another unit.
fn bounded<T: Ord + Copy + Into<LimitValue>>(
    field: PolicyField,
    value: &Sourced<T>,
    cap: Cap,
    cap_value: T,
) -> Option<CapViolation> {
    bounded_if_set(
        field,
        &Sourced::new(Some(value.value), value.source),
        cap,
        cap_value,
    )
}

/// Like [`bounded`] for a field whose `None` means "none" or "unlimited", which no cap bounds.
fn bounded_if_set<T: Ord + Copy + Into<LimitValue>>(
    field: PolicyField,
    value: &Sourced<Option<T>>,
    cap: Cap,
    cap_value: T,
) -> Option<CapViolation> {
    let set = value.value?;
    (set > cap_value).then(|| CapViolation {
        field,
        group: None,
        value: set.into(),
        cap,
        cap_value: cap_value.into(),
        source: value.source,
    })
}
#[cfg(test)]
#[path = "caps_test.rs"]
mod caps_test;
