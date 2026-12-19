//! The `authz.serve` rule of an op: whether a responder may serve it in the group it registers for.

use std::time::SystemTime;

use ostrel_auth::authz::{AuthzDecision, AuthzDefaultRules, Denial, ServeRule};
use ostrel_auth::cel::{CelCompiler, ClientIdentity, CompileError};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_registry::op_policy::{EffectiveOpPolicy, SourceLayer};

/// Why a responder may not serve an op.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ServeDenied {
    /// The op's rule does not compile under the node's current configuration, so no responder serves it.
    #[error("the op's authz.serve does not compile under the current configuration: {0}")]
    Uncompilable(CompileError),
    #[error("permission denied")]
    Denied(Denial),
}

/// Whether the op's `authz.serve`, or the cluster default standing in for an op that sets none, lets `client`
/// serve the op in `group`.
pub fn authorize_serve(
    policy: &EffectiveOpPolicy,
    client: &ClientIdentity,
    op: &OpId,
    group: &GroupName,
    compiler: &CelCompiler,
    defaults: &AuthzDefaultRules,
    now: SystemTime,
) -> Result<(), ServeDenied> {
    let decision = match policy.authz.serve.source {
        SourceLayer::Op | SourceLayer::Service => {
            ServeRule::compile_contract(compiler, &policy.authz.serve.value)
                .map_err(ServeDenied::Uncompilable)?
                .authorize(client, op, group, now)
        }
        SourceLayer::Builtin
        | SourceLayer::Cluster
        | SourceLayer::GroupOverride
        | SourceLayer::Caller => defaults.serve().authorize(client, op, group, now),
    };
    match decision {
        AuthzDecision::Allow => Ok(()),
        AuthzDecision::Deny(denial) => Err(ServeDenied::Denied(denial)),
    }
}

#[cfg(test)]
#[path = "serve_rule_test.rs"]
mod serve_rule_test;
