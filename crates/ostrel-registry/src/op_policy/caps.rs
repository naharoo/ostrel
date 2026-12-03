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

/// What a capped field resolved to when it exceeds its cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExceedingValue {
    Set(LimitValue),
    /// An unlimited value, which exceeds any cap that is set.
    Unlimited,
    /// An unset value that another field bounds in its place: an attempt cannot outlive its call, so an unset
    /// `attempt_timeout` is bounded by `timeout`.
    UnsetBoundedBy {
        field: PolicyField,
        bound: LimitValue,
    },
}

impl fmt::Display for ExceedingValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Set(value) => write!(f, "{value}"),
            Self::Unlimited => f.write_str("unlimited"),
            Self::UnsetBoundedBy { field, bound } => {
                write!(f, "unset, bounded by {field} = {bound}")
            }
        }
    }
}

/// A resolved value above its cap. Values are never clamped to a cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapViolation {
    pub field: PolicyField,
    /// The group of a per-group `group_max_in_flight` limit.
    pub group: Option<GroupName>,
    pub value: ExceedingValue,
    pub cap: Cap,
    pub cap_value: LimitValue,
    /// The layer that supplied the value, or the bound of an unset value.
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
/// default limit.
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
        attempt_timeout_violation(policy, caps),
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
        bounded_unless_unlimited(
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

/// The violation of a per-group `group_max_in_flight` limit, if a cap is set and the limit exceeds it.
pub(crate) fn group_limit_violation(
    group: &GroupName,
    limit: &Sourced<u32>,
    caps: &CapsConfig,
) -> Option<CapViolation> {
    bounded(
        PolicyField::GroupMaxInFlight,
        limit,
        Cap::MaxGroupMaxInFlight,
        caps.max_group_max_in_flight?,
    )
    .map(|violation| CapViolation {
        group: Some(group.clone()),
        ..violation
    })
}

/// An unset `attempt_timeout` is bounded by the op's `timeout`, so that bound is what the cap checks.
fn attempt_timeout_violation(
    policy: &EffectiveOpPolicy,
    caps: &CapsConfig,
) -> Option<CapViolation> {
    let cap_value = caps.max_attempt_timeout();
    let attempt_timeout = &policy.attempt_timeout;
    match attempt_timeout.value {
        Some(set) => bounded(
            PolicyField::AttemptTimeout,
            &Sourced::new(set, attempt_timeout.source),
            Cap::MaxAttemptTimeout,
            cap_value,
        ),
        None => over_cap(
            PolicyField::AttemptTimeout,
            &policy.timeout,
            Cap::MaxAttemptTimeout,
            cap_value,
            |bound| ExceedingValue::UnsetBoundedBy {
                field: PolicyField::Timeout,
                bound,
            },
        ),
    }
}

/// The violation of a field whose `None` means "unlimited": an unset cap bounds nothing, and a set cap is
/// exceeded by an unlimited value.
fn bounded_unless_unlimited<T: Ord + Copy + Into<LimitValue>>(
    field: PolicyField,
    value: &Sourced<Option<T>>,
    cap: Cap,
    cap_value: Option<T>,
) -> Option<CapViolation> {
    let cap_value = cap_value?;
    match value.value {
        Some(set) => bounded(field, &Sourced::new(set, value.source), cap, cap_value),
        None => Some(CapViolation {
            field,
            group: None,
            value: ExceedingValue::Unlimited,
            cap,
            cap_value: cap_value.into(),
            source: value.source,
        }),
    }
}

/// The violation of `value` if it is above `cap_value`.
fn bounded<T: Ord + Copy + Into<LimitValue>>(
    field: PolicyField,
    value: &Sourced<T>,
    cap: Cap,
    cap_value: T,
) -> Option<CapViolation> {
    over_cap(field, value, cap, cap_value, ExceedingValue::Set)
}

/// The violation of `field` if `value` is above `cap_value`, reported as `describe` renders the value. Both
/// share one type, so a value is never compared with a cap of another unit.
fn over_cap<T: Ord + Copy + Into<LimitValue>>(
    field: PolicyField,
    value: &Sourced<T>,
    cap: Cap,
    cap_value: T,
    describe: impl FnOnce(LimitValue) -> ExceedingValue,
) -> Option<CapViolation> {
    (value.value > cap_value).then(|| CapViolation {
        field,
        group: None,
        value: describe(value.value.into()),
        cap,
        cap_value: cap_value.into(),
        source: value.source,
    })
}

#[cfg(test)]
#[path = "caps_test.rs"]
mod caps_test;
