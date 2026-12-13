use ostrel_auth::cel::CelCompiler;
use ostrel_config::ListenerConfig;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `QUOTA_KEY_ANONYMOUS`: a warning for each quota of the op keyed by who calls, for each exposed label and
/// Listener serving it without client authentication, saying what happens to a caller nobody identified: the quota is
/// left out of its calls, or every one of its calls is rejected, or one of the two depending on the call. A key that
/// computes to something there is no warning. Quotas in the op's order, then labels in `expose` order, then
/// Listeners in config order.
pub(super) fn violations(
    op: &ResolvedOp<'_>,
    listeners: &[ListenerConfig],
    cel: &CelCompiler,
    _anonymous_tenant: Option<&str>,
) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let quotas = &policy.quotas;
    let mut found = Vec::new();
    for (quota, clause) in quotas
        .value
        .iter()
        .filter_map(|quota| Some((quota, cel.anonymous_caller_key(&quota.key, "").warning()?)))
    {
        for label in &policy.expose.value {
            for listener in listeners
                .iter()
                .filter(|listener| !listener.require_client_auth && listener.expose.contains(label))
            {
                found.push(op.violation(
                    SemanticRule::QuotaKeyAnonymous,
                    PolicyField::Quotas.path(),
                    quotas.source,
                    format!(
                        "quota `{}` {clause}; listener `{}` serves label `{label}` with `require_client_auth: false`",
                        quota.name, listener.name
                    ),
                ));
            }
        }
    }
    found
}

#[cfg(test)]
#[path = "quota_anonymous_test.rs"]
mod quota_anonymous_test;
