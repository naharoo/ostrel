use ostrel_gateway_proto::identifiers::MAX_OP_NAMES_BYTES;
use prost_reflect::MessageDescriptor;

use super::{ResolvedOp, SemanticRule, SemanticViolation};

/// `OP_NAMES_TOO_LONG`: an error for an op whose frames carry more bytes of names than the listener's message
/// floor counts: the full names of the op, its request, its response and each declared error, summed. A declared
/// error that resolves counts as the type it resolves to, and one that does not as it is written.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let method = op.method();
    let service = method.parent_service();
    let errors: usize = op
        .policy()
        .errors
        .value
        .iter()
        .map(|name| resolved(op, name).map_or(name.len(), |message| message.full_name().len()))
        .sum();
    let total = service.full_name().len()
        + "/".len()
        + method.name().len()
        + method.input().full_name().len()
        + method.output().full_name().len()
        + errors;
    if total <= MAX_OP_NAMES_BYTES {
        return Vec::new();
    }
    vec![op.violation_of_op(
        SemanticRule::OpNamesTooLong,
        format!(
            "the names of the op, its request, its response and its declared errors total {total} bytes, over the {MAX_OP_NAMES_BYTES} a frame may carry beside a payload"
        ),
    )]
}

/// A declared error name is resolved relative to the op's package first, then as a fully-qualified name.
fn resolved(op: &ResolvedOp<'_>, name: &str) -> Option<MessageDescriptor> {
    let service = op.method().parent_service();
    let pool = service.parent_pool();
    pool.get_message_by_name(&format!("{}.{name}", service.package_name()))
        .or_else(|| pool.get_message_by_name(name))
}

#[cfg(test)]
#[path = "op_names_test.rs"]
mod op_names_test;
