use super::{ResolvedOp, SemanticViolation};

pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let _ = op;
    Vec::new()
}

#[cfg(test)]
#[path = "broadcast_test.rs"]
mod broadcast_test;
