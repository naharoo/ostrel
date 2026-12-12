//! The call semantics the core loop does not support yet: every one of them is refused by name.

use std::fmt;

use ostrel_registry::op_policy::EffectiveOpPolicy;

/// A call semantic the core loop does not support yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedFeature {
    PayloadEncryption,
}

impl fmt::Display for UnsupportedFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadEncryption => f.write_str("payload encryption is not supported yet"),
        }
    }
}

/// Whether the op's policy stays inside what the core loop supports.
pub fn check_supported_semantics(policy: &EffectiveOpPolicy) -> Result<(), UnsupportedFeature> {
    if policy.encrypt_payloads.value {
        return Err(UnsupportedFeature::PayloadEncryption);
    }
    Ok(())
}

#[cfg(test)]
#[path = "supported_semantics_test.rs"]
mod supported_semantics_test;
