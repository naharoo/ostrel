//! The call semantics the core loop does not support yet: every one of them is refused by name.

use std::fmt;

use ostrel_config::QuotaConfig;
use ostrel_proto::identifiers::OpId;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::op_policy::EffectiveOpPolicy;

/// A call semantic the core loop does not support yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedFeature {
    ExchangePattern(ExchangePattern),
    BroadcastDispatch,
    AtLeastOnceDelivery,
    WaitForResponder,
    Retries,
    /// The op's policy sets a `progress_interval`, so its attempts are expected to report progress.
    ProgressRequirement,
    Idempotency,
    Quotas,
    PayloadEncryption,
}

impl fmt::Display for UnsupportedFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExchangePattern(exchange_pattern) => {
                write!(
                    f,
                    "the {} exchange pattern is not supported yet",
                    exchange_pattern.as_str_name()
                )
            }
            Self::BroadcastDispatch => f.write_str("BROADCAST dispatch is not supported yet"),
            Self::AtLeastOnceDelivery => f.write_str("AT_LEAST_ONCE delivery is not supported yet"),
            Self::WaitForResponder => f.write_str("waiting for responders is not supported yet"),
            Self::Retries => f.write_str("retries are not supported yet"),
            Self::ProgressRequirement => f.write_str("progress requirements are not supported yet"),
            Self::Idempotency => f.write_str("idempotency is not supported yet"),
            Self::Quotas => f.write_str("quotas are not supported yet"),
            Self::PayloadEncryption => f.write_str("payload encryption is not supported yet"),
        }
    }
}

/// Whether the op's policy and the cluster's quotas stay inside what the core loop supports.
pub fn check_supported_semantics(
    op: &OpId,
    policy: &EffectiveOpPolicy,
    exchange_pattern: ExchangePattern,
    cluster_quotas: &[QuotaConfig],
) -> Result<(), UnsupportedFeature> {
    if exchange_pattern != ExchangePattern::RequestResponse {
        return Err(UnsupportedFeature::ExchangePattern(exchange_pattern));
    }
    if policy.dispatch.value != ostrel_proto::ostrel::Dispatch::Unicast {
        return Err(UnsupportedFeature::BroadcastDispatch);
    }
    if policy.delivery.value != ostrel_proto::ostrel::Delivery::AtMostOnce {
        return Err(UnsupportedFeature::AtLeastOnceDelivery);
    }
    if !policy.wait_for_responder.value.is_zero() {
        return Err(UnsupportedFeature::WaitForResponder);
    }
    if policy.retry.max_attempts.value > 1 {
        return Err(UnsupportedFeature::Retries);
    }
    if policy.progress_interval.value.is_some() {
        return Err(UnsupportedFeature::ProgressRequirement);
    }
    if policy.idempotency.key_source.value.is_some() {
        return Err(UnsupportedFeature::Idempotency);
    }
    if !policy.quotas.value.is_empty() {
        return Err(UnsupportedFeature::Quotas);
    }
    if cluster_quotas
        .iter()
        .any(|quota| quota.ops.iter().any(|glob| glob.matches(&op.to_string())))
    {
        return Err(UnsupportedFeature::Quotas);
    }
    if policy.encrypt_payloads.value {
        return Err(UnsupportedFeature::PayloadEncryption);
    }
    Ok(())
}

#[cfg(test)]
#[path = "supported_semantics_test.rs"]
mod supported_semantics_test;
