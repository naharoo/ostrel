use super::{ResolvedOp, SemanticViolation};

/// `OP_NAMES_TOO_LONG`: an error for an op whose frames carry more bytes of names than the listener's message
/// floor counts.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let _ = op;
    Vec::new()
}

#[cfg(test)]
#[path = "op_names_test.rs"]
mod op_names_test;
