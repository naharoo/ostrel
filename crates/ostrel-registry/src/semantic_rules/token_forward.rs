use ostrel_config::ListenerConfig;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `TOKEN_FORWARD`: a warning for each exposed label and Listener serving it that accepts no user token, so a
/// call through it has none to forward. Labels in `expose` order, then Listeners in config order.
pub(super) fn violations(
    op: &ResolvedOp<'_>,
    listeners: &[ListenerConfig],
) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let forward_token = &policy.forward_token;
    if !forward_token.value {
        return Vec::new();
    }
    let mut found = Vec::new();
    for label in &policy.expose.value {
        for listener in listeners
            .iter()
            .filter(|listener| !listener.accept_user_auth && listener.expose.contains(label))
        {
            found.push(op.violation(
                SemanticRule::TokenForward,
                PolicyField::ForwardToken.path(),
                forward_token.source,
                format!(
                    "`forward_token` has no user token to forward from listener `{}`, which serves label `{label}` with `accept_user_auth: false`",
                    listener.name
                ),
            ));
        }
    }
    found
}

#[cfg(test)]
#[path = "token_forward_test.rs"]
mod token_forward_test;
