//! CEL expressions: the environment each kind of expression is compiled in, compile-time checking, and bounded
//! evaluation.
//!
//! An expression is compiled once, at config load ([`CelCompiler::compile_config_expression`]) or at contract push
//! ([`CelCompiler::compile_contract_expression`]), and evaluated many times with the [`Variables`] of its environment.

mod budget;
mod checker;
mod compiler;
pub(crate) mod cost;
mod defaults;
mod environment;
mod error;
mod functions;
mod identity;
mod limits;
mod shape;
#[cfg(test)]
pub(crate) mod test_support;
mod value;
mod variables;

pub use compiler::{AnonymousCallerKey, CelCompiler, CompiledExpression, ExpressionResult};
pub use defaults::DEFAULT_SCOPE_EXPRESSION;
pub use environment::{
    CelEnvironment, EvaluationFailureEffect, RequestSchema, ResultType, Variable, VariableSet,
};
pub use error::{CompileError, EvaluationError, EvaluationFailure};
pub use identity::{
    AttributeValue, Attributes, CallIdentity, CallerIdentity, Claims, ClientIdentity,
};
pub use limits::{CelLimits, CelLimitsError};
pub use variables::Variables;
