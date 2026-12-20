use std::time::SystemTime;

use ostrel_config::CelExpression;
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use prost_reflect::{DynamicMessage, MessageDescriptor};

use super::attach::is_anonymous;
use super::decision::{AuthzDecision, Denial};
use crate::cel::{
    Attributes, CallIdentity, CallerIdentity, CelCompiler, CelEnvironment, ClientIdentity,
    CompileError, CompiledExpression, RequestSchema, Variables,
};

/// An op's `authz.call` rule, or `auth.authz.default_call` standing in for it; evaluated at admission.
#[derive(Debug, Clone)]
pub struct CallRule(CompiledExpression<bool>);

/// An op's `authz.serve` rule, or `auth.authz.default_serve`; evaluated per op when a Responder registers.
#[derive(Debug, Clone)]
pub struct ServeRule(CompiledExpression<bool>);

/// An op's `authz.cancel` rule, or `auth.authz.default_cancel`; evaluated for cancel requests from the data plane.
#[derive(Debug, Clone)]
pub struct CancelRule(CompiledExpression<bool>);

impl CallRule {
    /// Compiles `auth.authz.default_call`. No request type is known for a default, so it may not reference `request`;
    /// it then evaluates with the request of any op.
    pub fn compile_config(
        compiler: &CelCompiler,
        source: &CelExpression,
    ) -> Result<Self, CompileError> {
        compiler
            .compile_config_expression(
                CelEnvironment::AuthzCall(RequestSchema::Unavailable),
                source.as_str(),
            )
            .map(Self)
    }

    /// Compiles a contract's `authz.call` against the op's request type, probing it with the default request.
    pub fn compile_contract(
        compiler: &CelCompiler,
        source: &CelExpression,
        request: MessageDescriptor,
    ) -> Result<Self, CompileError> {
        compiler
            .compile_contract_expression(
                CelEnvironment::AuthzCall(RequestSchema::Message(request)),
                source.as_str(),
            )
            .map(Self)
    }

    pub fn source(&self) -> &str {
        self.0.source()
    }

    pub fn authorize(
        &self,
        client: &ClientIdentity,
        user: &Attributes,
        tenant: &str,
        request: &DynamicMessage,
        op: &OpId,
        now: SystemTime,
    ) -> AuthzDecision {
        AuthzDecision::from_evaluation(self.0.evaluate(&Variables::Call {
            client,
            user,
            tenant,
            request,
            op,
            now,
        }))
    }
}

impl ServeRule {
    pub fn compile_config(
        compiler: &CelCompiler,
        source: &CelExpression,
    ) -> Result<Self, CompileError> {
        compiler
            .compile_config_expression(CelEnvironment::AuthzServe, source.as_str())
            .map(Self)
    }

    pub fn compile_contract(
        compiler: &CelCompiler,
        source: &CelExpression,
    ) -> Result<Self, CompileError> {
        compiler
            .compile_contract_expression(CelEnvironment::AuthzServe, source.as_str())
            .map(Self)
    }

    pub fn source(&self) -> &str {
        self.0.source()
    }

    pub fn authorize(
        &self,
        client: &ClientIdentity,
        op: &OpId,
        group: &GroupName,
        now: SystemTime,
    ) -> AuthzDecision {
        AuthzDecision::from_evaluation(self.0.evaluate(&Variables::Serve {
            client,
            op,
            group,
            now,
        }))
    }
}

impl CancelRule {
    pub fn compile_config(
        compiler: &CelCompiler,
        source: &CelExpression,
    ) -> Result<Self, CompileError> {
        compiler
            .compile_config_expression(CelEnvironment::AuthzCancel, source.as_str())
            .map(Self)
    }

    pub fn compile_contract(
        compiler: &CelCompiler,
        source: &CelExpression,
    ) -> Result<Self, CompileError> {
        compiler
            .compile_contract_expression(CelEnvironment::AuthzCancel, source.as_str())
            .map(Self)
    }

    pub fn source(&self) -> &str {
        self.0.source()
    }

    /// An anonymous caller is denied before the rule is evaluated, so no rule can let it cancel.
    pub fn authorize(
        &self,
        call: &CallIdentity,
        caller: &CallerIdentity,
        op: &OpId,
        now: SystemTime,
    ) -> AuthzDecision {
        if is_anonymous(caller) {
            return AuthzDecision::Deny(Denial::AnonymousCaller);
        }
        AuthzDecision::from_evaluation(self.0.evaluate(&Variables::Cancel {
            call,
            caller,
            op,
            now,
        }))
    }
}

#[cfg(test)]
#[path = "rule_test.rs"]
mod rule_test;
