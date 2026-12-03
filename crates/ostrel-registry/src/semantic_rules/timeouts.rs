use ostrel_config::ConfigDuration;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::{LimitValue, PolicyField};

/// The shortest `progress_interval`: SDKs coalesce progress to at most one report a second, and the rest leaves
/// margin for network and Backend latency.
const MIN_PROGRESS_INTERVAL: ConfigDuration = ConfigDuration::from_secs(5);

/// `ATTEMPT_TIMEOUT`, `WAIT_LT_TIMEOUT` and `PROGRESS_INTERVAL`.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let timeout = LimitValue::from(policy.timeout.value);
    let mut found = Vec::new();
    if let Some(attempt_timeout) = policy.attempt_timeout.value
        && attempt_timeout > policy.timeout.value
    {
        found.push(op.violation(
            SemanticRule::AttemptTimeout,
            PolicyField::AttemptTimeout.path(),
            policy.attempt_timeout.source,
            format!(
                "`attempt_timeout` {} is longer than `timeout` {timeout}",
                LimitValue::from(attempt_timeout)
            ),
        ));
    }
    let wait = &policy.wait_for_responder;
    if wait.value >= policy.timeout.value {
        found.push(op.violation(
            SemanticRule::WaitLtTimeout,
            PolicyField::WaitForResponder.path(),
            wait.source,
            format!(
                "`wait_for_responder` {} is not shorter than `timeout` {timeout}",
                LimitValue::from(wait.value)
            ),
        ));
    }
    if let Some(interval) = policy.progress_interval.value {
        let shown = LimitValue::from(interval);
        let mut progress = |message: String| {
            found.push(op.violation(
                SemanticRule::ProgressInterval,
                PolicyField::ProgressInterval.path(),
                policy.progress_interval.source,
                message,
            ));
        };
        if interval < MIN_PROGRESS_INTERVAL {
            progress(format!(
                "`progress_interval` {shown} is shorter than the minimum {}",
                LimitValue::from(MIN_PROGRESS_INTERVAL)
            ));
        }
        if interval >= policy.timeout.value {
            progress(format!(
                "`progress_interval` {shown} is not shorter than `timeout` {timeout}"
            ));
        }
    }
    found
}

#[cfg(test)]
#[path = "timeouts_test.rs"]
mod timeouts_test;
