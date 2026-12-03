use std::fmt;
use std::time::Duration;

use ostrel_config::{ByteSize, CapsConfig, format_duration};
use ostrel_proto::identifiers::GroupName;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LimitValue {
    Duration(Duration),
    Bytes(ByteSize),
    Count(u64),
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
#[error("Op Policy exceeds its caps: {}", ViolationsDisplay(.violations))]
pub struct CapsExceeded {
    /// Never empty, in [`Cap::ALL`] order.
    pub violations: Vec<CapViolation>,
}

pub(super) struct ViolationsDisplay<'a>(pub(super) &'a [CapViolation]);

impl fmt::Display for ViolationsDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, violation) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{violation}")?;
        }
        Ok(())
    }
}

/// Every value of `policy` above its cap in `caps`, in [`Cap::ALL`] order with per-group limits after the
/// default limit. "None" and "unlimited" values are bounded by no cap.
pub(crate) fn cap_violations(policy: &EffectiveOpPolicy, caps: &CapsConfig) -> Vec<CapViolation> {
    let mut violations = Vec::new();
    for bound in bounded_fields(policy, caps) {
        let cap = bound.cap;
        violations.extend(bound.violation());
        if cap == Cap::MaxGroupMaxInFlight {
            violations.extend(
                policy
                    .group_max_in_flight
                    .per_group
                    .iter()
                    .filter_map(|(group, limit)| group_limit_violation(group, limit, caps)),
            );
        }
    }
    violations
}

fn bounded_fields(policy: &EffectiveOpPolicy, caps: &CapsConfig) -> [Bounded; 15] {
    [
        Bounded::new(
            PolicyField::Timeout,
            duration(&policy.timeout),
            Cap::MaxTimeout,
            LimitValue::Duration(caps.max_timeout),
        ),
        Bounded::new(
            PolicyField::AttemptTimeout,
            optional_duration(&policy.attempt_timeout),
            Cap::MaxAttemptTimeout,
            LimitValue::Duration(caps.max_attempt_timeout()),
        ),
        Bounded::new(
            PolicyField::WaitForResponder,
            duration(&policy.wait_for_responder),
            Cap::MaxWaitForResponder,
            LimitValue::Duration(caps.max_wait_for_responder),
        ),
        Bounded::new(
            PolicyField::IdempotencyWindow,
            duration(&policy.idempotency.window),
            Cap::MaxDedupWindow,
            LimitValue::Duration(caps.max_dedup_window),
        ),
        Bounded::new(
            PolicyField::IdempotencyMaxCachedResultBytes,
            bytes(&policy.idempotency.max_cached_result_bytes),
            Cap::MaxCachedResultBytes,
            LimitValue::Bytes(caps.max_cached_result_bytes),
        ),
        Bounded::new(
            PolicyField::RetryMaxAttempts,
            count(&policy.retry.max_attempts),
            Cap::MaxRetryAttempts,
            LimitValue::Count(caps.max_retry_attempts.into()),
        ),
        Bounded::new(
            PolicyField::MaxRedeliveries,
            count(&policy.max_redeliveries),
            Cap::MaxRedeliveries,
            LimitValue::Count(caps.max_redeliveries.into()),
        ),
        Bounded::new(
            PolicyField::StreamWindowItems,
            count(&policy.stream.window_items),
            Cap::MaxStreamWindowItems,
            LimitValue::Count(caps.max_stream_window_items.into()),
        ),
        Bounded::new(
            PolicyField::StreamWindowBytes,
            bytes(&policy.stream.window_bytes),
            Cap::MaxStreamWindowBytes,
            LimitValue::Bytes(caps.max_stream_window_bytes),
        ),
        Bounded::new(
            PolicyField::StreamMaxItemBytes,
            bytes(&policy.stream.max_item_bytes),
            Cap::MaxItemBytes,
            LimitValue::Bytes(caps.max_item_bytes),
        ),
        Bounded::new(
            PolicyField::StreamIdleTimeout,
            duration(&policy.stream.idle_timeout),
            Cap::MaxIdleTimeout,
            LimitValue::Duration(caps.max_idle_timeout),
        ),
        Bounded::new(
            PolicyField::MaxRequestBytes,
            bytes(&policy.max_request_bytes),
            Cap::MaxRequestBytes,
            LimitValue::Bytes(caps.max_request_bytes),
        ),
        Bounded::new(
            PolicyField::MaxResponseBytes,
            bytes(&policy.max_response_bytes),
            Cap::MaxResponseBytes,
            LimitValue::Bytes(caps.max_response_bytes),
        ),
        Bounded::new(
            PolicyField::GroupMaxInFlight,
            optional_count(&policy.group_max_in_flight.default_limit),
            Cap::MaxGroupMaxInFlight,
            group_max_in_flight_cap(caps),
        ),
        Bounded::new(
            PolicyField::ResultRetention,
            duration(&policy.result_retention),
            Cap::MaxResultRetention,
            LimitValue::Duration(caps.max_result_retention),
        ),
    ]
}

/// One resolved value and the cap that bounds it; a `None` value is bounded by no cap.
struct Bounded {
    field: PolicyField,
    value: Sourced<Option<LimitValue>>,
    cap: Cap,
    cap_value: LimitValue,
}

impl Bounded {
    fn new(
        field: PolicyField,
        value: Sourced<Option<LimitValue>>,
        cap: Cap,
        cap_value: LimitValue,
    ) -> Self {
        Self {
            field,
            value,
            cap,
            cap_value,
        }
    }

    fn violation(self) -> Option<CapViolation> {
        let value = self.value.value?;
        (value > self.cap_value).then_some(CapViolation {
            field: self.field,
            group: None,
            value,
            cap: self.cap,
            cap_value: self.cap_value,
            source: self.value.source,
        })
    }
}

/// The violation of a per-group `group_max_in_flight` limit, if it exceeds its cap.
pub(crate) fn group_limit_violation(
    group: &GroupName,
    limit: &Sourced<u32>,
    caps: &CapsConfig,
) -> Option<CapViolation> {
    let value = LimitValue::Count(limit.value.into());
    let cap_value = group_max_in_flight_cap(caps);
    (value > cap_value).then(|| CapViolation {
        field: PolicyField::GroupMaxInFlight,
        group: Some(group.clone()),
        value,
        cap: Cap::MaxGroupMaxInFlight,
        cap_value,
        source: limit.source,
    })
}

fn group_max_in_flight_cap(caps: &CapsConfig) -> LimitValue {
    LimitValue::Count(caps.max_group_max_in_flight.into())
}

fn duration(sourced: &Sourced<Duration>) -> Sourced<Option<LimitValue>> {
    Sourced::new(Some(LimitValue::Duration(sourced.value)), sourced.source)
}

fn optional_duration(sourced: &Sourced<Option<Duration>>) -> Sourced<Option<LimitValue>> {
    Sourced::new(sourced.value.map(LimitValue::Duration), sourced.source)
}

fn bytes(sourced: &Sourced<ByteSize>) -> Sourced<Option<LimitValue>> {
    Sourced::new(Some(LimitValue::Bytes(sourced.value)), sourced.source)
}

fn count(sourced: &Sourced<u32>) -> Sourced<Option<LimitValue>> {
    Sourced::new(
        Some(LimitValue::Count(sourced.value.into())),
        sourced.source,
    )
}

fn optional_count(sourced: &Sourced<Option<u32>>) -> Sourced<Option<LimitValue>> {
    Sourced::new(
        sourced.value.map(|count| LimitValue::Count(count.into())),
        sourced.source,
    )
}

#[cfg(test)]
#[path = "caps_test.rs"]
mod caps_test;
