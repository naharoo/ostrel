use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `FORWARD_TOKEN_UNENCRYPTED`: a warning for an op whose effective `forward_token` is true while the cluster has
/// no payload encryption provider, so the user token it forwards is kept unencrypted in the Backend until the
/// call ends.
pub(super) fn violations(op: &ResolvedOp<'_>, payload_encryption: bool) -> Vec<SemanticViolation> {
    let forward_token = &op.policy().forward_token;
    if !forward_token.value || payload_encryption {
        return Vec::new();
    }
    vec![op.violation(
        SemanticRule::ForwardTokenUnencrypted,
        PolicyField::ForwardToken.path(),
        forward_token.source,
        "`forward_token` keeps the user token of each call unencrypted in the Backend until the call ends, because the cluster has no `crypto.payload_encryption` provider".to_owned(),
    )]
}

#[cfg(test)]
#[path = "token_unencrypted_test.rs"]
mod token_unencrypted_test;
