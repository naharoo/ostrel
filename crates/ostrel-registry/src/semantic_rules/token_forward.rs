use ostrel_config::ListenerConfig;

use super::{ResolvedOp, SemanticViolation};

pub(super) fn violations(
    op: &ResolvedOp<'_>,
    listeners: &[ListenerConfig],
) -> Vec<SemanticViolation> {
    let _ = (op, listeners);
    Vec::new()
}

#[cfg(test)]
#[path = "token_forward_test.rs"]
mod token_forward_test;
