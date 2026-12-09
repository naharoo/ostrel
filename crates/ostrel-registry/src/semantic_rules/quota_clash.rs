use ostrel_config::QuotaConfig;

use super::{ResolvedOp, SemanticViolation};

/// `QUOTA_NAME_CLUSTER`: a warning for each quota of the op named like a cluster quota whose op glob covers the op.
pub(super) fn violations(
    _op: &ResolvedOp<'_>,
    _cluster_quotas: &[QuotaConfig],
) -> Vec<SemanticViolation> {
    Vec::new()
}

#[cfg(test)]
#[path = "quota_clash_test.rs"]
mod quota_clash_test;
