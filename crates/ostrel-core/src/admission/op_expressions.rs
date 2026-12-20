//! The expressions of an op's policy: the call rule, the target group and the dedup scope.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::authz::{
    AuthzDecision, AuthzDefaultRules, CallRule, CallRuleCache, GroupTargetCache,
};
use ostrel_auth::cel::{
    CelCompiler, CelEnvironment, DEFAULT_SCOPE_EXPRESSION, RequestSchema, Variables,
};
use ostrel_config::CelExpression;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_registry::op_policy::{EffectiveOpPolicy, PolicyField, SourceLayer};
use prost_reflect::{DynamicMessage, ReflectMessage as _};

use crate::admission::caller::Caller;
use crate::admission::rejection::Rejection;

/// The call an expression is evaluated for.
pub struct CallContext<'a> {
    pub op: &'a OpId,
    pub caller: &'a Caller,
    pub request: &'a DynamicMessage,
    pub now: SystemTime,
}

/// Whether the op's call rule allows the call.
pub fn authorize_call(
    policy: &EffectiveOpPolicy,
    context: &CallContext<'_>,
    compiler: &CelCompiler,
    defaults: &AuthzDefaultRules,
    rules: &CallRuleCache,
) -> Result<(), Rejection> {
    let decision = match policy.authz.call.source {
        SourceLayer::Op | SourceLayer::Service => {
            let request = context.request.descriptor();
            let rule = rules
                .rule(&policy.authz.call.value, &request, || {
                    CallRule::compile_contract(compiler, &policy.authz.call.value, request.clone())
                })
                .map_err(|error| Rejection::ExpressionUncompilable {
                    field: PolicyField::AuthzCall,
                    error,
                })?;
            rule.authorize(
                &context.caller.client,
                &context.caller.user,
                &context.caller.tenant,
                context.request,
                context.op,
                context.now,
            )
        }
        SourceLayer::Builtin
        | SourceLayer::Cluster
        | SourceLayer::GroupOverride
        | SourceLayer::Caller => defaults.call().authorize(
            &context.caller.client,
            &context.caller.user,
            &context.caller.tenant,
            context.request,
            context.op,
            context.now,
        ),
    };
    match decision {
        AuthzDecision::Allow => Ok(()),
        AuthzDecision::Deny(denial) => Err(Rejection::PermissionDenied(denial)),
    }
}

/// The group the op's target expression names, if it has one.
pub fn resolve_target(
    policy: &EffectiveOpPolicy,
    context: &CallContext<'_>,
    compiler: &CelCompiler,
    targets: &GroupTargetCache,
) -> Result<Option<String>, Rejection> {
    let Some(target) = &policy.group_selection.target.value else {
        return Ok(None);
    };
    let source = policy.group_selection.target.source;
    let expression = match source {
        SourceLayer::Op | SourceLayer::Service => {
            let request = context.request.descriptor();
            targets.rule(target, &request, || {
                compile(
                    compiler,
                    target,
                    source,
                    CelEnvironment::GroupTarget(RequestSchema::Message(request.clone())),
                )
            })
        }
        SourceLayer::Builtin
        | SourceLayer::Cluster
        | SourceLayer::GroupOverride
        | SourceLayer::Caller => compile(
            compiler,
            target,
            source,
            CelEnvironment::GroupTarget(RequestSchema::Unavailable),
        )
        .map(Arc::new),
    }
    .map_err(|error| Rejection::ExpressionUncompilable {
        field: PolicyField::GroupSelectionTarget,
        error,
    })?;
    let target = expression
        .evaluate(&Variables::Call {
            client: &context.caller.client,
            user: &context.caller.user,
            tenant: &context.caller.tenant,
            request: context.request,
            op: context.op,
            now: context.now,
        })
        .map_err(Rejection::TargetUnresolved)?;
    Ok(Some(target))
}

/// The dedup scope of a call of `op` the party makes, which is also the scope the attach and cancel rules read
/// the party's own identity by. It never reads the request, so a party that names a call rather than making
/// one has a scope too.
pub fn resolve_scope(
    policy: &EffectiveOpPolicy,
    caller: &Caller,
    op: &OpId,
    compiler: &CelCompiler,
) -> Result<String, Rejection> {
    let default_scope = CelExpression::new(DEFAULT_SCOPE_EXPRESSION);
    let (source, scope) = match policy.idempotency.key_source.value {
        Some(_) => (
            policy.idempotency.scope.source,
            &policy.idempotency.scope.value,
        ),
        None => (SourceLayer::Builtin, &default_scope),
    };
    let expression = compile(compiler, scope, source, CelEnvironment::Scope).map_err(|error| {
        Rejection::ExpressionUncompilable {
            field: PolicyField::IdempotencyScope,
            error,
        }
    })?;
    expression
        .evaluate(&Variables::Scope {
            client: &caller.client,
            user: &caller.user,
            tenant: &caller.tenant,
            op,
        })
        .map_err(Rejection::ScopeUnresolved)
}

/// Compiles an expression of the policy, as a contract expression when a contract supplied it.
pub(crate) fn compile(
    compiler: &CelCompiler,
    expression: &CelExpression,
    source: SourceLayer,
    environment: CelEnvironment,
) -> Result<ostrel_auth::cel::CompiledExpression<String>, ostrel_auth::cel::CompileError> {
    match source {
        SourceLayer::Op | SourceLayer::Service => {
            compiler.compile_contract_expression(environment, expression.as_str())
        }
        SourceLayer::Builtin
        | SourceLayer::Cluster
        | SourceLayer::GroupOverride
        | SourceLayer::Caller => {
            compiler.compile_config_expression(environment, expression.as_str())
        }
    }
}

#[cfg(test)]
#[path = "op_expressions_test.rs"]
mod op_expressions_test;
