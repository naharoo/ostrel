//! CEL expressions: the environment each kind of expression is compiled in, compile-time checking, and bounded
//! evaluation.
//!
//! An expression is compiled at config load ([`CelCompiler::compile_config_expression`]) or at contract push
//! ([`CelCompiler::compile_contract_expression`]) and evaluated with the [`Variables`] of its environment. A call
//! compiles the expressions of its op again, except those of the environments that read no request schema (the
//! scope and the serve and cancel rules), which the compiler keeps by text up to
//! [`CelCompiler::MEMOIZED_EXPRESSIONS`]; the call rules and the group target expressions are compiled at each call.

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
