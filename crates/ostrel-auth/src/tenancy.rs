//! Tenant resolution: the `tenancy.tenant` expression, evaluated once per call over the caller's `client` and `user`.

use ostrel_config::TenancyConfig;

use crate::cel::{
    Attributes, CelCompiler, CelEnvironment, ClientIdentity, CompileError, CompiledExpression,
    EvaluationError, Variables,
};

/// The compiled `tenancy.tenant` expression.
#[derive(Debug, Clone)]
pub struct TenantExpression(CompiledExpression<String>);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("tenancy.tenant: {0}")]
pub struct TenancyError(pub CompileError);

/// The tenant expression failed to evaluate; the call is rejected `REJECTED/INVALID_ARGUMENT`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("tenancy.tenant failed to evaluate: {0}")]
pub struct TenantUnresolved(pub EvaluationError);

impl TenantExpression {
    pub fn compile(compiler: &CelCompiler, config: &TenancyConfig) -> Result<Self, TenancyError> {
        compiler
            .compile_config_expression(CelEnvironment::Tenant, config.tenant.as_str())
            .map(Self)
            .map_err(TenancyError)
    }

    /// The caller's tenant; `""` is a valid tenant, meaning none.
    pub fn resolve(
        &self,
        client: &ClientIdentity,
        user: &Attributes,
    ) -> Result<String, TenantUnresolved> {
        self.0
            .evaluate(&Variables::Tenancy { client, user })
            .map_err(TenantUnresolved)
    }
}

#[cfg(test)]
#[path = "tenancy_test.rs"]
mod tenancy_test;
