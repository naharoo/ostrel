use ostrel_auth::cel::CelCompiler;
use ostrel_config::{ListenerConfig, QuotaConfig};

use crate::contract_descriptor::exchange_pattern;
use crate::contract_ops::ContractOp;
use crate::op_policy::ClusterPolicy;
use crate::semantic_rules::{SemanticRuleErrors, SemanticRules, SemanticViolation};
use crate::servability::{UnservableLabel, unservable_labels};

/// What the cluster config makes of a contract: the cluster's Op Policy and caps, its CEL limits and its
/// Listeners and quotas. A push is checked against it, and a node re-validates every loaded op against it.
pub struct ContractRules {
    policy: ClusterPolicy,
    cel: CelCompiler,
    listeners: Vec<ListenerConfig>,
    cluster_quotas: Vec<QuotaConfig>,
    payload_encryption: bool,
    anonymous_tenant: Option<String>,
}

impl ContractRules {
    pub fn new(
        policy: ClusterPolicy,
        cel: CelCompiler,
        listeners: Vec<ListenerConfig>,
        cluster_quotas: Vec<QuotaConfig>,
    ) -> Self {
        Self {
            policy,
            cel,
            listeners,
            cluster_quotas,
            payload_encryption: false,
            anonymous_tenant: Some(String::new()),
        }
    }

    /// Whether the cluster has a payload encryption provider. A cluster is taken to have none until told so.
    #[must_use]
    pub fn with_payload_encryption(self, configured: bool) -> Self {
        Self {
            payload_encryption: configured,
            ..self
        }
    }

    /// Whether the cluster has a payload encryption provider.
    pub fn has_payload_encryption(&self) -> bool {
        self.payload_encryption
    }

    /// The tenant the cluster's `tenancy.tenant` gives a caller nobody identified, or none where it cannot
    /// resolve one. A cluster is taken to give such a caller the empty tenant until told otherwise.
    #[must_use]
    pub fn with_anonymous_tenant(self, tenant: Option<String>) -> Self {
        Self {
            anonymous_tenant: tenant,
            ..self
        }
    }

    pub fn policy(&self) -> &ClusterPolicy {
        &self.policy
    }

    pub fn cel(&self) -> &CelCompiler {
        &self.cel
    }

    /// The warnings of ops that satisfy every semantic rule; otherwise every error and warning.
    pub fn check_semantics(
        &self,
        ops: &[ContractOp],
    ) -> Result<Vec<SemanticViolation>, SemanticRuleErrors> {
        let resolved: Vec<_> = ops.iter().map(ContractOp::resolved).collect();
        SemanticRules::new(&self.cel, &self.listeners, &self.cluster_quotas)
            .with_payload_encryption(self.payload_encryption)
            .with_anonymous_tenant(self.anonymous_tenant.as_deref())
            .check(&resolved)
    }

    /// The labels of the op's effective `expose` that no Listener can serve it on.
    pub fn unservable_labels(&self, op: &ContractOp) -> Vec<UnservableLabel> {
        unservable_labels(
            &self.listeners,
            exchange_pattern(op.method()),
            op.policy().dispatch.value,
            &op.policy().expose.value,
        )
    }
}

#[cfg(test)]
#[path = "contract_rules_test.rs"]
mod contract_rules_test;
