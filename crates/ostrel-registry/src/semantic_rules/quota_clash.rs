use ostrel_config::QuotaConfig;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::contract_ops::op_id;
use crate::op_policy::PolicyField;

/// `QUOTA_NAME_CLUSTER`: a warning for each quota of the op named like a cluster quota whose op glob covers the
/// op. A call of the op would hold the name twice and end `REJECTED/POLICY_INVALID`. Quotas in the op's order; the
/// first cluster quota of the name that covers the op, and its first glob that does, is the one named.
pub(super) fn violations(
    op: &ResolvedOp<'_>,
    cluster_quotas: &[QuotaConfig],
) -> Vec<SemanticViolation> {
    let id = op_id(op.method()).to_string();
    let quotas = &op.policy().quotas;
    quotas
        .value
        .iter()
        .filter_map(|quota| {
            let glob = cluster_quotas
                .iter()
                .filter(|cluster| cluster.name == quota.name)
                .find_map(|cluster| cluster.ops.iter().find(|glob| glob.matches(&id)))?;
            Some(op.violation(
                SemanticRule::QuotaNameCluster,
                PolicyField::Quotas.path(),
                quotas.source,
                format!(
                    "quota `{name}` has the name of cluster quota `{name}`, whose op glob `{glob}` covers this op, so every call to the op ends `REJECTED/POLICY_INVALID`",
                    name = quota.name,
                    glob = glob.as_str()
                ),
            ))
        })
        .collect()
}

#[cfg(test)]
#[path = "quota_clash_test.rs"]
mod quota_clash_test;
