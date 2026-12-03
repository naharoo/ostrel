use super::{ResolvedOp, SemanticViolation};

pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let _ = op;
    Vec::new()
}

#[cfg(test)]
#[path = "key_field_test.rs"]
mod key_field_test;
