use std::collections::BTreeSet;

use prost_reflect::MessageDescriptor;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `ERRORS_RESOLVE`: every declared error names a message type of the contract's pool, and no two name the same.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let errors = &op.policy().errors;
    let mut declared = BTreeSet::new();
    let mut found = Vec::new();
    for name in &errors.value {
        let message = match resolve(op, name) {
            None => format!("`{name}` does not resolve to a message type"),
            Some(error_type) if !declared.insert(error_type.full_name().to_owned()) => format!(
                "`{name}` resolves to `{}`, which is already declared",
                error_type.full_name()
            ),
            Some(_) => continue,
        };
        found.push(op.violation(
            SemanticRule::ErrorsResolve,
            PolicyField::Errors.path(),
            errors.source,
            message,
        ));
    }
    found
}

/// A declared error name is resolved relative to the op's package first, then as a fully-qualified name.
fn resolve(op: &ResolvedOp<'_>, name: &str) -> Option<MessageDescriptor> {
    let service = op.method().parent_service();
    let pool = service.parent_pool();
    pool.get_message_by_name(&format!("{}.{name}", service.package_name()))
        .or_else(|| pool.get_message_by_name(name))
}

#[cfg(test)]
#[path = "declared_errors_test.rs"]
mod declared_errors_test;
