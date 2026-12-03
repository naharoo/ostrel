use super::{ResolvedOp, SemanticViolation};

pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let _ = op;
    Vec::new()
}

#[cfg(test)]
#[path = "delivery_test.rs"]
mod delivery_test;
