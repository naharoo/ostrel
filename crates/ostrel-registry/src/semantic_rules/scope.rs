use ostrel_auth::cel::CelCompiler;

use super::{ResolvedOp, SemanticViolation};

pub(super) fn violations(op: &ResolvedOp<'_>, cel: &CelCompiler) -> Vec<SemanticViolation> {
    let _ = (op, cel);
    Vec::new()
}

#[cfg(test)]
#[path = "scope_test.rs"]
mod scope_test;
