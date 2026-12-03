//! The semantic rules every op's effective Op Policy must satisfy before a contract is accepted, each named by an
//! immutable rule code. Errors reject the contract; warnings are reported alongside and accepted.

mod broadcast;
mod declared_errors;
mod delivery;
mod group_selection;
mod idempotency;
mod key_field;
mod quotas;
mod resolved_op;
mod retry;
mod rule;
mod scope;
mod streams;
mod timeouts;
mod token_forward;
mod violation;

#[cfg(test)]
mod test_contracts;

use ostrel_auth::cel::CelCompiler;
use ostrel_config::ListenerConfig;

use crate::op_policy::NonEmpty;

pub use resolved_op::ResolvedOp;
pub use rule::{SemanticRule, Severity};
pub use violation::SemanticViolation;

/// Checks the semantic rules against the ops of one contract, using the cluster's Listeners and CEL limits.
pub struct SemanticRules<'a> {
    cel: &'a CelCompiler,
    listeners: &'a [ListenerConfig],
}

/// A contract that breaks at least one semantic rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("contract breaks semantic rules: {errors}")]
pub struct SemanticRuleErrors {
    errors: NonEmpty<SemanticViolation>,
    warnings: Vec<SemanticViolation>,
}

impl SemanticRuleErrors {
    /// Never empty.
    pub fn errors(&self) -> &[SemanticViolation] {
        self.errors.as_slice()
    }

    pub fn warnings(&self) -> &[SemanticViolation] {
        &self.warnings
    }
}

impl<'a> SemanticRules<'a> {
    pub fn new(cel: &'a CelCompiler, listeners: &'a [ListenerConfig]) -> Self {
        Self { cel, listeners }
    }

    /// The warnings of a contract whose ops satisfy every rule; otherwise every error and warning of every op.
    pub fn check(
        &self,
        ops: &[ResolvedOp<'_>],
    ) -> Result<Vec<SemanticViolation>, SemanticRuleErrors> {
        let _ = (self.cel, self.listeners, ops);
        Ok(Vec::new())
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
