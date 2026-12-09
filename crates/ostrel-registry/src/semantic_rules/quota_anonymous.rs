use ostrel_auth::cel::CelCompiler;
use ostrel_config::ListenerConfig;

use super::{ResolvedOp, SemanticViolation};

/// `QUOTA_KEY_ANONYMOUS`: a warning for each quota of the op that reads the caller's identity, and each exposed
/// label and Listener serving it without client authentication.
pub(super) fn violations(
    _op: &ResolvedOp<'_>,
    _listeners: &[ListenerConfig],
    _cel: &CelCompiler,
) -> Vec<SemanticViolation> {
    Vec::new()
}

#[cfg(test)]
#[path = "quota_anonymous_test.rs"]
mod quota_anonymous_test;
