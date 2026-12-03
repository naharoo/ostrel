use ostrel_auth::cel::{
    CelCompiler, CelEnvironment, CompileError, ExpressionResult, RequestSchema,
};
use ostrel_config::CelExpression;

use crate::contract_descriptor::ElementPath;
use crate::contract_ops::ContractOp;
use crate::op_policy::{SourceLayer, Sourced};

error_list!(
    /// Every contract expression that does not compile, each once.
    CelErrors of CelError
);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {source}")]
pub struct CelError {
    pub path: ElementPath,
    pub source: CompileError,
}

/// Compiles and type-checks each contract expression of each op in its CEL environment: `authz.call`,
/// `authz.serve`, `authz.cancel`, `group_selection.target`, each quota `key` and `idempotency.scope`, with
/// `request` typed by the op's request message. Expressions the cluster config supplied were compiled at config
/// load and are not compiled again.
pub(crate) fn compile_contract_expressions(
    ops: &[ContractOp],
    cel: &CelCompiler,
) -> Result<(), CelErrors> {
    let mut errors = Vec::new();
    for op in ops {
        let compiler = OpExpressions { op, cel };
        let policy = op.policy();
        let request = || RequestSchema::Message(op.method().input());
        let found = [
            compiler.compile::<bool>(
                &policy.authz.call,
                CelEnvironment::AuthzCall(request()),
                "authz.call",
            ),
            compiler.compile::<bool>(
                &policy.authz.serve,
                CelEnvironment::AuthzServe,
                "authz.serve",
            ),
            compiler.compile::<bool>(
                &policy.authz.cancel,
                CelEnvironment::AuthzCancel,
                "authz.cancel",
            ),
        ]
        .into_iter()
        .chain(policy.group_selection.target.value.as_ref().map(|target| {
            compiler.compile_source::<String>(
                target.as_str(),
                policy.group_selection.target.source,
                CelEnvironment::GroupTarget(request()),
                "group_selection.target",
            )
        }))
        .chain(policy.quotas.value.iter().map(|quota| {
            compiler.compile_source::<String>(
                &quota.key,
                policy.quotas.source,
                CelEnvironment::QuotaKey(request()),
                &format!("quotas[{}].key", quota.name),
            )
        }))
        .chain([compiler.compile::<String>(
            &policy.idempotency.scope,
            CelEnvironment::Scope,
            "idempotency.scope",
        )])
        .flatten();
        for error in found {
            if !errors.contains(&error) {
                errors.push(error);
            }
        }
    }
    CelErrors::new(errors).map_or(Ok(()), Err)
}

struct OpExpressions<'a> {
    op: &'a ContractOp,
    cel: &'a CelCompiler,
}

impl OpExpressions<'_> {
    fn compile<T: ExpressionResult>(
        &self,
        expression: &Sourced<CelExpression>,
        environment: CelEnvironment,
        field: &str,
    ) -> Option<CelError> {
        self.compile_source::<T>(
            expression.value.as_str(),
            expression.source,
            environment,
            field,
        )
    }

    fn compile_source<T: ExpressionResult>(
        &self,
        source: &str,
        layer: SourceLayer,
        environment: CelEnvironment,
        field: &str,
    ) -> Option<CelError> {
        if !from_contract(layer) {
            return None;
        }
        self.cel
            .compile_contract_expression::<T>(environment, source)
            .err()
            .map(|source| CelError {
                path: ElementPath::option(self.op.method(), field, layer),
                source,
            })
    }
}

/// Whether an expression came from the contract's options rather than the cluster config.
fn from_contract(layer: SourceLayer) -> bool {
    match layer {
        SourceLayer::Service | SourceLayer::Op => true,
        SourceLayer::Builtin
        | SourceLayer::Cluster
        | SourceLayer::GroupOverride
        | SourceLayer::Caller => false,
    }
}

#[cfg(test)]
#[path = "expressions_test.rs"]
mod expressions_test;
