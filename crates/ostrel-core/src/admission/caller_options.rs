//! The call options a caller may set, and how they tighten the op's policy.

use std::time::Duration;

use ostrel_config::ConfigDuration;
use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::group_selection;
use ostrel_registry::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced};

use crate::admission::rejection::Rejection;

/// The options a caller may set on a call. An option the caller leaves unset leaves the policy's value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallOptions {
    pub timeout: Option<prost_types::Duration>,
    pub wait_for_responder: Option<prost_types::Duration>,
    /// Zero leaves the policy's value too.
    pub max_attempts: Option<u32>,
    pub target_group: Option<String>,
    pub idempotency_key: Option<String>,
    /// What the caller can hold of the items a streaming call's Responder sends, in items; zero leaves the
    /// policy's window, and a value above the window is lowered to it.
    pub initial_credits: u32,
    /// The same, in bytes.
    pub initial_credit_bytes: u64,
}

/// The op's policy after the caller's options tightened it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TightenedPolicy {
    pub timeout: Duration,
    pub wait_for_responder: Duration,
    pub max_attempts: u32,
    pub target_group: Option<GroupName>,
    pub idempotency_key: Option<String>,
}

/// The policy of the call: the op's policy with the caller's tighter values.
pub fn tighten_caller_options(
    policy: &EffectiveOpPolicy,
    options: &CallOptions,
) -> Result<TightenedPolicy, Rejection> {
    let timeout = match &options.timeout {
        Some(timeout) => {
            let timeout = non_negative(timeout)
                .filter(|timeout| !timeout.is_zero())
                .ok_or(Rejection::TimeoutNotPositive)?;
            let whole_milliseconds = Duration::from_millis(milliseconds(timeout));
            if whole_milliseconds.is_zero() {
                return Err(Rejection::TimeoutUnderAMillisecond);
            }
            whole_milliseconds.min(policy.timeout.value.as_duration())
        }
        None => policy.timeout.value.as_duration(),
    };
    let wait_for_responder = match &options.wait_for_responder {
        Some(wait) => {
            let wait = non_negative(wait).ok_or(Rejection::WaitForResponderNegative)?;
            wait.min(policy.wait_for_responder.value.as_duration())
        }
        None => policy.wait_for_responder.value.as_duration(),
    };
    let max_attempts = match options.max_attempts {
        Some(0) | None => policy.retry.max_attempts.value,
        Some(attempts) => attempts.min(policy.retry.max_attempts.value),
    };
    let target_group = match &options.target_group {
        Some(group) => {
            if policy.group_selection.mode.value != group_selection::Mode::Targeted {
                return Err(Rejection::TargetGroupNotTargeted);
            }
            Some(GroupName::try_from(group.as_str()).map_err(Rejection::TargetGroupInvalid)?)
        }
        None => None,
    };
    let idempotency_key = match &options.idempotency_key {
        Some(_) if policy.idempotency.key_source.value.is_none() => {
            return Err(Rejection::IdempotencyKeyNotAccepted);
        }
        key => key.clone(),
    };
    Ok(TightenedPolicy {
        timeout,
        wait_for_responder,
        max_attempts,
        target_group,
        idempotency_key,
    })
}

/// The target group of the call: the op's computed target, or the caller's when the op computes none. A
/// TARGETED op always has one, so a call that names neither is rejected.
pub fn match_target_group(
    computed: Option<&GroupName>,
    requested: Option<&GroupName>,
) -> Result<GroupName, Rejection> {
    match (computed, requested) {
        (Some(computed), None) => Ok(computed.clone()),
        (Some(computed), Some(requested)) if computed == requested => Ok(computed.clone()),
        (Some(_), Some(requested)) => Err(Rejection::TargetGroupMismatch {
            requested: requested.clone(),
        }),
        (None, Some(requested)) => Ok(requested.clone()),
        (None, None) => Err(Rejection::TargetGroupMissing),
    }
}

/// The op's policy with the caller's values, each sourced from the caller.
pub fn tightened_policy(
    policy: &EffectiveOpPolicy,
    tightened: &TightenedPolicy,
) -> EffectiveOpPolicy {
    let mut effective = policy.clone();
    effective.timeout = Sourced::new(
        ConfigDuration::from_millis(milliseconds(tightened.timeout)),
        SourceLayer::Caller,
    );
    effective.wait_for_responder = Sourced::new(
        ConfigDuration::from_millis(milliseconds(tightened.wait_for_responder)),
        SourceLayer::Caller,
    );
    effective.retry.max_attempts = Sourced::new(tightened.max_attempts, SourceLayer::Caller);
    effective
}

/// The milliseconds of a duration, rounded down, saturating at `u64::MAX` for a duration no `u64` of
/// milliseconds can hold. A `stop_grace` or timeout that long is one the Backends never see end, which is what
/// the saturated value means to them.
pub fn milliseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The magnitude of a protobuf duration, or `None` when it is negative. Zero is a duration: a caller that
/// waits zero for a responder asks not to wait, while a timeout of zero is refused by its own caller.
fn non_negative(duration: &prost_types::Duration) -> Option<Duration> {
    if duration.seconds < 0 || (duration.seconds == 0 && duration.nanos < 0) {
        return None;
    }
    let seconds = u64::try_from(duration.seconds).ok()?;
    let nanos = u32::try_from(duration.nanos).ok()?;
    Some(Duration::new(seconds, nanos))
}

#[cfg(test)]
#[path = "caller_options_test.rs"]
mod caller_options_test;
