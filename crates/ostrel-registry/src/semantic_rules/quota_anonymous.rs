use ostrel_auth::cel::{AnonymousCallerKey, CelCompiler};
use ostrel_config::ListenerConfig;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `QUOTA_KEY_ANONYMOUS`: a warning for each quota of the op whose key reads the caller's identity, for each
/// exposed label and Listener serving it without client authentication: a caller nobody identified has an empty
/// key there, and a quota with an empty key is not applied to the call. Quotas in the op's order, then labels in
/// `expose` order, then Listeners in config order.
pub(super) fn violations(
    op: &ResolvedOp<'_>,
    listeners: &[ListenerConfig],
    cel: &CelCompiler,
) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let quotas = &policy.quotas;
    let mut found = Vec::new();
    for quota in quotas
        .value
        .iter()
        .filter(|quota| cel.anonymous_caller_key(&quota.key) != AnonymousCallerKey::ReadsNoCaller)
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
                        "quota `{}` reads the caller's identity, so its key is empty for a caller nobody identified and the quota is not applied to that caller; listener `{}` serves label `{label}` with `require_client_auth: false`",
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
