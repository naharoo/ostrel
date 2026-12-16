use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `ENCRYPTION_WITHOUT_PROVIDER`: an error for an op whose effective `encrypt_payloads` is true while the cluster
/// has no payload encryption provider. The op is invalid rather than stored in the clear.
pub(super) fn violations(op: &ResolvedOp<'_>, payload_encryption: bool) -> Vec<SemanticViolation> {
    let encrypt_payloads = &op.policy().encrypt_payloads;
    if !encrypt_payloads.value || payload_encryption {
        return Vec::new();
    }
    vec![op.violation(
        SemanticRule::EncryptionWithoutProvider,
        PolicyField::EncryptPayloads.path(),
        encrypt_payloads.source,
        "`encrypt_payloads` asks for the payloads of each call to be encrypted, but the cluster has no `crypto.payload_encryption` provider, so the op is invalid and every call to it ends `REJECTED/POLICY_INVALID`".to_owned(),
    )]
}

#[cfg(test)]
#[path = "encryption_without_provider_test.rs"]
mod encryption_without_provider_test;
