use ostrel_auth::cel::{CelCompiler, CelEnvironment, CompileError, VariableSet};

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `SCOPE_IDENTITY_ONLY`: the dedup scope references no `request`, so attach and cancel, which have none, can
/// recompute it. Every other compile error of the scope is the CEL check's to report.
pub(super) fn violations(op: &ResolvedOp<'_>, cel: &CelCompiler) -> Vec<SemanticViolation> {
    let scope = &op.policy().idempotency.scope;
    match cel.compile_contract_expression::<String>(CelEnvironment::Scope, scope.value.as_str()) {
        Err(CompileError::RequestInIdentityOnlyScope) => vec![op.violation(
            SemanticRule::ScopeIdentityOnly,
            PolicyField::IdempotencyScope.path(),
            scope.source,
            format!(
                "`idempotency.scope` references `request`; a scope may reference only {}",
                identity_variables()
            ),
        )],
        Ok(_) | Err(_) => Vec::new(),
    }
}

/// The identity variables as a list for a message: `` `client`, `user`, `tenant` and `op` ``.
fn identity_variables() -> String {
    let variables = VariableSet::Scope.variables();
    let mut text = String::new();
    for (index, variable) in variables.iter().enumerate() {
        if index + 1 == variables.len() && index > 0 {
            text.push_str(" and ");
        } else if index > 0 {
            text.push_str(", ");
        }
        text.push('`');
        text.push_str(variable.name());
        text.push('`');
    }
    text
}

#[cfg(test)]
#[path = "scope_test.rs"]
mod scope_test;
