//! The semantic rules every op's effective Op Policy must satisfy before a contract is accepted, each named by an
//! immutable rule code. Errors reject the contract; warnings are reported alongside and accepted.

mod broadcast;
mod declared_errors;
mod delivery;
mod encryption_without_provider;
mod group_selection;
mod idempotency;
mod key_field;
mod op_names;
mod quota_anonymous;
mod quota_clash;
mod quotas;
mod resolved_op;
mod retry;
mod rule;
mod scope;
mod streams;
mod timeouts;
mod token_forward;
mod token_unencrypted;
mod violation;

#[cfg(test)]
mod test_contracts;

use ostrel_auth::cel::CelCompiler;
use ostrel_config::{ListenerConfig, QuotaConfig};

use crate::op_policy::NonEmpty;

pub use resolved_op::ResolvedOp;
pub use rule::{SemanticRule, Severity};
pub use violation::SemanticViolation;

/// Checks the semantic rules against the ops of one contract, using the cluster's Listeners and CEL limits.
pub struct SemanticRules<'a> {
    cel: &'a CelCompiler,
    listeners: &'a [ListenerConfig],
    cluster_quotas: &'a [QuotaConfig],
    payload_encryption: bool,
    anonymous_tenant: Option<&'a str>,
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
    pub fn new(
        cel: &'a CelCompiler,
        listeners: &'a [ListenerConfig],
        cluster_quotas: &'a [QuotaConfig],
    ) -> Self {
        Self {
            cel,
            listeners,
            cluster_quotas,
            payload_encryption: false,
            anonymous_tenant: Some(""),
        }
    }

    /// Tells the rules whether the cluster has a payload encryption provider, which decides whether a token
    /// an op forwards is kept unencrypted. Without this the cluster is taken to have none.
    #[must_use]
    pub fn with_payload_encryption(self, configured: bool) -> Self {
        Self {
            payload_encryption: configured,
            ..self
        }
    }

    /// The tenant the cluster's `tenancy.tenant` gives a caller nobody identified, or none where it cannot
    /// resolve one, so that no such caller is ever admitted. Without this the tenant is taken to be `""`.
    #[must_use]
    pub fn with_anonymous_tenant(self, tenant: Option<&'a str>) -> Self {
        Self {
            anonymous_tenant: tenant,
            ..self
        }
    }

    /// The warnings of a contract whose ops satisfy every rule; otherwise every error and warning of every op.
    /// Violations are listed op by op in the given order, and within an op in [`SemanticRule::ALL`] order.
    pub fn check(
        &self,
        ops: &[ResolvedOp<'_>],
    ) -> Result<Vec<SemanticViolation>, SemanticRuleErrors> {
        let (errors, warnings): (Vec<_>, Vec<_>) = ops
            .iter()
            .flat_map(|op| self.op_violations(op))
            .partition(|violation| violation.severity() == Severity::Error);
        NonEmpty::new(errors).map_or(Ok(warnings.clone()), |errors| {
            Err(SemanticRuleErrors { errors, warnings })
        })
    }

    fn op_violations(&self, op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
        let mut found = delivery::violations(op);
        found.extend(idempotency::violations(op));
        found.extend(key_field::violations(op));
        found.extend(broadcast::violations(op));
        found.extend(group_selection::violations(op));
        found.extend(retry::violations(op));
        found.extend(timeouts::violations(op));
        found.extend(scope::violations(op, self.cel));
        found.extend(streams::violations(op));
        found.extend(declared_errors::violations(op));
        found.extend(quotas::violations(op));
        found.extend(token_forward::violations(op, self.listeners));
        found.extend(token_unencrypted::violations(op, self.payload_encryption));
        found.extend(encryption_without_provider::violations(
            op,
            self.payload_encryption,
        ));
        found.extend(quota_anonymous::violations(
            op,
            self.listeners,
            self.cel,
            self.anonymous_tenant,
        ));
        found.extend(quota_clash::violations(op, self.cluster_quotas));
        found.extend(op_names::violations(op));
        found.sort_by_key(|violation| violation.rule);
        found
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
