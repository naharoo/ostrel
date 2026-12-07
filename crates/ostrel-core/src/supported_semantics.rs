//! The call semantics the core loop does not support yet: every one of them is refused by name.

use std::fmt;

use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::op_policy::EffectiveOpPolicy;

/// A call semantic the core loop does not support yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedFeature {
    ExchangePattern(ExchangePattern),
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
            Self::PayloadEncryption => f.write_str("payload encryption is not supported yet"),
        }
    }
}

/// Whether the op's policy stays inside what the core loop supports.
pub fn check_supported_semantics(
    policy: &EffectiveOpPolicy,
    exchange_pattern: ExchangePattern,
) -> Result<(), UnsupportedFeature> {
    if exchange_pattern != ExchangePattern::RequestResponse {
        return Err(UnsupportedFeature::ExchangePattern(exchange_pattern));
    }
    if policy.encrypt_payloads.value {
        return Err(UnsupportedFeature::PayloadEncryption);
    }
    Ok(())
}

#[cfg(test)]
#[path = "supported_semantics_test.rs"]
mod supported_semantics_test;
