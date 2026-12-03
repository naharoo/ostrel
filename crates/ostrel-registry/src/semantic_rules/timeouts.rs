use super::{ResolvedOp, SemanticViolation};

pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let _ = op;
    Vec::new()
}

#[cfg(test)]
#[path = "timeouts_test.rs"]
mod timeouts_test;
