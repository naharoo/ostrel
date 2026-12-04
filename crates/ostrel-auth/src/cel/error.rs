use std::fmt;
use std::time::Duration;

use cel::ExecutionError;

use super::environment::{CelEnvironment, ResultType, VariableSet};

/// Why an expression was rejected at config load or contract push.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error("the environment yields {environment} results, not {requested}")]
    EnvironmentResultType {
        environment: ResultType,
        requested: ResultType,
    },
    #[error("expression is {length} bytes long, over auth.cel.max_expression_length {limit}")]
    ExpressionTooLong { length: usize, limit: usize },
    #[error("syntax error: {message}")]
    Syntax { message: String },
    #[error("unknown variable `{name}`")]
    UnknownVariable { name: String },
    #[error("`request` is not available to a scope expression (SCOPE_IDENTITY_ONLY)")]
    RequestInIdentityOnlyScope,
    #[error("`request` is referenced but its message type is not known here")]
    RequestSchemaUnavailable,
    #[error("`{path}` has no field `{field}`")]
    UnknownField { path: String, field: String },
    #[error("cannot select `{field}` from `{path}`, a {operand}")]
    InvalidSelection {
        path: String,
        field: String,
        operand: String,
    },
    #[error("cannot index `{path}`, a {operand}")]
    InvalidIndex { path: String, operand: String },
    #[error("cannot iterate over `{path}`, a {operand}")]
    NotIterable { path: String, operand: String },
    #[error("unknown function `{name}`")]
    UnknownFunction { name: String },
    #[error("`{function}` has no overload taking {arguments} argument(s){}", if *receiver { " on a receiver" } else { "" })]
    NoOverloadForArity {
        function: String,
        arguments: usize,
        receiver: bool,
    },
    #[error("constructing `{type_name}` is not supported")]
    MessageConstruction { type_name: String },
    #[error("expected a {expected} result, found {found}")]
    ResultTypeMismatch { expected: ResultType, found: String },
    #[error("estimated cost {estimated} is over auth.cel.max_cost {limit}")]
    CostLimitExceeded { estimated: u64, limit: u64 },
    #[error("evaluation against the default request failed: {message}")]
    ProbeFailed {
        message: String,
        /// Boxed so that an error holding a `CompileError` stays small enough to be returned by value.
        #[source]
        source: Box<EvaluationError>,
    },
    #[error("{environment:?} expressions cannot come from a contract")]
    NotAContractEnvironment { environment: CelEnvironment },
}

/// The cause of a failed CEL evaluation.
#[derive(Debug, Clone)]
pub enum EvaluationFailure {
    /// Boxed so that an error holding an `EvaluationFailure` stays small enough to be returned by value.
    Execution(Box<ExecutionError>),
    InvalidValue(String),
}

impl EvaluationFailure {
    pub(crate) fn execution(error: ExecutionError) -> Self {
        Self::Execution(Box::new(error))
    }

    pub(crate) fn invalid_value(message: impl Into<String>) -> Self {
        Self::InvalidValue(message.into())
    }
}

impl PartialEq for EvaluationFailure {
    fn eq(&self, other: &Self) -> bool {
        self.to_string() == other.to_string()
    }
}

impl Eq for EvaluationFailure {}

impl fmt::Display for EvaluationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Execution(error) => error.fmt(f),
            Self::InvalidValue(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for EvaluationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Execution(error) => Some(error.as_ref()),
            Self::InvalidValue(_) => None,
        }
    }
}

/// Why an evaluation produced no result; what that means for the caller is the environment's
/// [`EvaluationFailureEffect`](super::EvaluationFailureEffect).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvaluationError {
    #[error("evaluation cost went over auth.cel.max_cost {limit}")]
    CostLimitExceeded { limit: u64 },
    #[error("evaluation ran past auth.cel.eval_timeout {limit:?}")]
    Timeout { limit: Duration },
    #[error("the expression needs {expected:?} variables, {provided:?} were provided")]
    VariablesMismatch {
        expected: VariableSet,
        provided: VariableSet,
    },
    #[error("the expression was compiled for request type {expected}, got {provided}")]
    RequestTypeMismatch { expected: String, provided: String },
    #[error("expected a {expected} result, found {found}")]
    UnexpectedResultType { expected: ResultType, found: String },
    /// A map key, message field or list element the expression reads is absent.
    #[error("missing value: {message}")]
    MissingValue { message: String },
    #[error("evaluation failed: {message}")]
    Failed {
        message: String,
        #[source]
        source: EvaluationFailure,
    },
}
