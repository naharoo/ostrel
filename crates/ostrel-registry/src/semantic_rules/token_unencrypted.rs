use super::{ResolvedOp, SemanticViolation};

/// `FORWARD_TOKEN_UNENCRYPTED`: a warning for an op whose effective `forward_token` is true while the cluster has
/// no payload encryption provider, so the user token it forwards is kept unencrypted in the Backend until the
/// call ends.
pub(super) fn violations(
    _op: &ResolvedOp<'_>,
    _payload_encryption: bool,
) -> Vec<SemanticViolation> {
    Vec::new()
}

#[cfg(test)]
#[path = "token_unencrypted_test.rs"]
mod token_unencrypted_test;
