use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use cel::{Context, Env, ExecutionError, Program, Value};
use prost_reflect::{DynamicMessage, MessageDescriptor, ReflectMessage};

use super::budget::{EvaluationBudget, Exhaustion};
use super::checker::Checker;
use super::cost::CostEstimate;
use super::environment::{CelEnvironment, RequestSchema, ResultType};
use super::error::{CompileError, EvaluationError, EvaluationFailure};
use super::functions::FunctionCatalogue;
use super::identity::{AttributeValue, Attributes, CallerIdentity, Claims, ClientIdentity};
use super::limits::CelLimits;
use super::value::{
    attributes_value, call_value, caller_value, claims_value, client_value, empty_call_value,
    empty_op_value, group_value, op_value, request_value, timestamp, type_name,
};
use super::variables::Variables;

/// Compiles expressions for the environments of Ostrel's CEL dialect under one set of [`CelLimits`].
pub struct CelCompiler {
    runtime: Arc<Env>,
    functions: FunctionCatalogue,
    limits: CelLimits,
    compilations: AtomicU64,
    memoized: Mutex<HashMap<MemoKey, Box<dyn Any + Send + Sync>>>,
}

/// Whether an expression was read from the cluster config or from a contract, which the program of a contract
/// expression is probed for and a config expression's is not.
#[derive(Clone, Copy)]
enum ExpressionOrigin {
    Config = 0,
    Contract = 1,
}

/// An expression a compiler keeps once it compiled it: the environment (of those whose variables hold no
/// request schema), the result type and the text.
type MemoKey = (u8, TypeId, String);

/// A checked expression, evaluated to a `T`: `bool`, `String` or [`AttributeValue`], as its environment yields.
pub struct CompiledExpression<T> {
    environment: CelEnvironment,
    source: String,
    program: Arc<Program>,
    runtime: Arc<Env>,
    limits: CelLimits,
    iteration_allowance: u64,
    result: PhantomData<fn() -> T>,
}

/// The Rust type of an environment's [`ResultType`].
pub trait ExpressionResult: sealed::FromCel + 'static {}

impl ExpressionResult for bool {}
impl ExpressionResult for String {}
impl ExpressionResult for AttributeValue {}

mod sealed {
    use cel::Value;

    use super::super::environment::ResultType;
    use super::super::error::EvaluationError;

    pub trait FromCel: Sized {
        const RESULT_TYPE: ResultType;

        fn from_cel(value: Value) -> Result<Self, EvaluationError>;
    }
}

impl sealed::FromCel for bool {
    const RESULT_TYPE: ResultType = ResultType::Bool;

    fn from_cel(value: Value) -> Result<Self, EvaluationError> {
        if let Value::Bool(value) = value {
            Ok(value)
        } else {
            Err(unexpected_result(ResultType::Bool, &value))
        }
    }
}

impl sealed::FromCel for String {
    const RESULT_TYPE: ResultType = ResultType::String;

    fn from_cel(value: Value) -> Result<Self, EvaluationError> {
        if let Value::String(value) = &value {
            Ok(value.to_string())
        } else {
            Err(unexpected_result(ResultType::String, &value))
        }
    }
}

impl sealed::FromCel for AttributeValue {
    const RESULT_TYPE: ResultType = ResultType::Attribute;

    fn from_cel(value: Value) -> Result<Self, EvaluationError> {
        let attribute = match &value {
            Value::String(value) => Some(Self::String(value.to_string())),
            Value::Bool(value) => Some(Self::Bool(*value)),
            Value::Int(value) => Some(Self::Int(*value)),
            Value::List(elements) => elements
                .iter()
                .map(string_element)
                .collect::<Option<Vec<_>>>()
                .map(Self::StringList),
            Value::Map(_)
            | Value::Function(..)
            | Value::UInt(_)
            | Value::Float(_)
            | Value::Bytes(_)
            | Value::Duration(_)
            | Value::Timestamp(_)
            | Value::Opaque(_)
            | Value::Struct(_)
            | Value::Null => None,
        };
        attribute.ok_or_else(|| unexpected_result(ResultType::Attribute, &value))
    }
}

fn string_element(element: &Value) -> Option<String> {
    if let Value::String(element) = element {
        Some(element.to_string())
    } else {
        None
    }
}

fn unexpected_result(expected: ResultType, found: &Value) -> EvaluationError {
    EvaluationError::UnexpectedResultType {
        expected,
        found: type_name(found).to_owned(),
    }
}

/// The environment every expression is compiled and evaluated in: the standard library without optional values, plus
/// the `strings` extension.
#[expect(
    clippy::expect_used,
    reason = "registering a bundled extension on a fresh standard environment cannot clash"
)]
pub(super) fn dialect_runtime() -> Env {
    let mut runtime = Env::stdlib().with_optional_support(false);
    runtime
        .add_extension(cel::extensions::strings)
        .expect("the strings extension registers on the standard environment");
    runtime
}

/// The variables that hold who calls: all of them are empty for a call nobody identified.
const CALLER_VARIABLES: [&str; 3] = ["client", "user", "tenant"];

/// The variables of a call that differ from call to call whoever calls.
const CALL_VARIABLES: [&str; 3] = ["request", "op", "now"];

/// How a quota key reads for a caller that no client identified and whose user token gives no attribute the key
/// reads: the one a listener that requires no client auth admits, whose `client` and `user` are empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnonymousCallerKey {
    /// The key names none of `client`, `user` and `tenant`, so who calls does not change it.
    ReadsNoCaller,
    /// The key computes to the empty string, so the quota is left out of the calls of such a caller.
    LeftOut,
    /// The key cannot be computed, and a call whose quota key cannot be computed is rejected.
    Rejected,
    /// The key computes to something, so the quota applies to such a caller under that key.
    Applied,
    /// The key also reads the request, the op or the time, so what it computes is known only per call.
    Undetermined,
}

impl AnonymousCallerKey {
    /// What a warning says of a quota with this key, after the quota's name; none where nothing is to be said:
    /// the key does not read who calls, or computes to something for a caller nobody identified.
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::ReadsNoCaller | Self::Applied => None,
            Self::LeftOut => Some(
                "is keyed by who calls: its key is empty for a caller that no client identified and whose user token gives no attribute the key reads, so the quota is left out of that caller's calls",
            ),
            Self::Rejected => Some(
                "is keyed by who calls: its key cannot be computed for a caller that no client identified and whose user token gives no attribute the key reads, so every call of that caller is rejected with `QUOTA_KEY_UNRESOLVED`",
            ),
            Self::Undetermined => Some(
                "is keyed by who calls and by the call: for a caller that no client identified and whose user token gives no attribute the key reads, its key may be empty, so the quota is left out of the call, or may not be computable, so the call is rejected with `QUOTA_KEY_UNRESOLVED`, and which it is depends on the call",
            ),
        }
    }
}

impl CelCompiler {
    /// How many compiled expressions a compiler keeps. The first this many distinct texts stay for the compiler's
    /// lifetime, texts that nothing uses any more included: nothing is evicted, so past it an expression not yet
    /// kept is compiled at each use, as if none were kept.
    pub const MEMOIZED_EXPRESSIONS: usize = 4096;

    pub fn new(limits: CelLimits) -> Self {
        let runtime = Arc::new(dialect_runtime());
        Self {
            functions: FunctionCatalogue::new(Arc::clone(&runtime)),
            runtime,
            limits,
            compilations: AtomicU64::new(0),
            memoized: Mutex::default(),
        }
    }

    /// How many expressions this compiler compiled, a memoized use not counting.
    pub fn compilations(&self) -> u64 {
        self.compilations.load(Ordering::SeqCst)
    }

    /// The tag of the environments an expression may be kept for: those that read no request schema, so the text
    /// and the environment alone make the program. Other environments are compiled at each use.
    const fn memo_tag(environment: &CelEnvironment) -> Option<u8> {
        match environment {
            CelEnvironment::Scope => Some(0),
            CelEnvironment::AuthzServe => Some(1),
            CelEnvironment::AuthzCancel => Some(2),
            CelEnvironment::AttributeMapping
            | CelEnvironment::FederationCondition
            | CelEnvironment::FederationClientId
            | CelEnvironment::Tenant
            | CelEnvironment::AuthzCall(_)
            | CelEnvironment::GroupTarget(_)
            | CelEnvironment::QuotaKey(_)
            | CelEnvironment::ControlRole
            | CelEnvironment::RegistryOwnership => None,
        }
    }

    /// How the quota key `source` reads for a caller nobody identified, evaluated the way a call evaluates its
    /// key, with the tenant the cluster's `tenancy.tenant` gives such a caller. An expression that does not
    /// parse reads nobody.
    pub fn anonymous_caller_key(&self, source: &str, tenant: &str) -> AnonymousCallerKey {
        let Ok(program) = self.runtime.compile(source) else {
            return AnonymousCallerKey::ReadsNoCaller;
        };
        let references = program.references();
        let reads = |variables: &[&str]| {
            variables
                .iter()
                .any(|variable| references.has_variable(variable))
        };
        if !reads(&CALLER_VARIABLES) {
            return AnonymousCallerKey::ReadsNoCaller;
        }
        if reads(&CALL_VARIABLES) {
            return AnonymousCallerKey::Undetermined;
        }
        let environment = CelEnvironment::QuotaKey(RequestSchema::Unavailable);
        match self.compile::<String>(environment, source) {
            Ok(key) => key.for_nobody(tenant),
            Err(_unchecked) => AnonymousCallerKey::Undetermined,
        }
    }

    /// Whether the expression `source` reads `request`. An expression that does not parse is taken to read it:
    /// whoever asks is deciding what to withhold, and a guess that withholds nothing would be the unsafe one.
    pub fn reads_request(&self, source: &str) -> bool {
        self.runtime
            .compile(source)
            .map_or(true, |program| program.references().has_variable("request"))
    }

    /// Compiles an expression from the cluster config, checking it against its environment.
    pub fn compile_config_expression<T: ExpressionResult>(
        &self,
        environment: CelEnvironment,
        source: &str,
    ) -> Result<CompiledExpression<T>, CompileError> {
        self.memoized(
            ExpressionOrigin::Config,
            environment,
            source,
            |environment| self.compile(environment, source),
        )
    }

    /// Compiles an expression from a contract's IDL options: checks it like a config expression, then evaluates it
    /// once against a default request and empty identities, rejecting it unless that evaluation succeeds or fails only
    /// for a missing value.
    pub fn compile_contract_expression<T: ExpressionResult>(
        &self,
        environment: CelEnvironment,
        source: &str,
    ) -> Result<CompiledExpression<T>, CompileError> {
        if !environment.is_contract_environment() {
            return Err(CompileError::NotAContractEnvironment { environment });
        }
        self.memoized(
            ExpressionOrigin::Contract,
            environment,
            source,
            |environment| {
                let expression = self.compile(environment, source)?;
                expression.probe()?;
                Ok(expression)
            },
        )
    }

    /// `build`'s answer, or the one kept for the same origin, environment, result type and text. A failure is
    /// never kept, and nothing is kept once the memory is full.
    fn memoized<T: ExpressionResult>(
        &self,
        origin: ExpressionOrigin,
        environment: CelEnvironment,
        source: &str,
        build: impl FnOnce(CelEnvironment) -> Result<CompiledExpression<T>, CompileError>,
    ) -> Result<CompiledExpression<T>, CompileError> {
        let key = Self::memo_tag(&environment)
            .map(|tag| (tag * 2 + origin as u8, TypeId::of::<T>(), source.to_owned()));
        if let Some(key) = &key
            && let Some(kept) = self
                .memoized
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(key)
                .and_then(|kept| kept.downcast_ref::<CompiledExpression<T>>())
        {
            return Ok(kept.clone());
        }
        let expression = build(environment)?;
        if let Some(key) = key {
            let mut memoized = self.memoized.lock().unwrap_or_else(PoisonError::into_inner);
            if memoized.len() < Self::MEMOIZED_EXPRESSIONS {
                let _earlier = memoized.insert(key, Box::new(expression.clone()));
            }
        }
        Ok(expression)
    }

    fn compile<T: ExpressionResult>(
        &self,
        environment: CelEnvironment,
        source: &str,
    ) -> Result<CompiledExpression<T>, CompileError> {
        let _earlier = self.compilations.fetch_add(1, Ordering::SeqCst);
        let result_type = environment.result_type();
        if T::RESULT_TYPE != result_type {
            return Err(CompileError::EnvironmentResultType {
                environment: result_type,
                requested: T::RESULT_TYPE,
            });
        }
        let limit = self.limits.max_expression_length();
        if source.len() > limit {
            return Err(CompileError::ExpressionTooLong {
                length: source.len(),
                limit,
            });
        }
        let program = self
            .runtime
            .compile(source)
            .map_err(|errors| CompileError::Syntax {
                message: errors.to_string(),
            })?;
        let shape = Checker::new(&environment, &self.functions, self.runtime.types())
            .check(program.expression())?;
        if !shape.may_be(result_type) {
            return Err(CompileError::ResultTypeMismatch {
                expected: result_type,
                found: shape.name(),
            });
        }
        let cost = CostEstimate::of(program.expression());
        let iteration_allowance = cost.iteration_allowance(self.limits.max_cost()).ok_or(
            CompileError::CostLimitExceeded {
                estimated: cost.single_pass,
                limit: self.limits.max_cost(),
            },
        )?;
        Ok(CompiledExpression {
            environment,
            source: source.to_owned(),
            program: Arc::new(program),
            runtime: Arc::clone(&self.runtime),
            limits: self.limits,
            iteration_allowance,
            result: PhantomData,
        })
    }
}

impl<T: ExpressionResult> CompiledExpression<T> {
    pub fn environment(&self) -> &CelEnvironment {
        &self.environment
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Evaluates the expression; on error, what to do is the environment's
    /// [`EvaluationFailureEffect`](super::EvaluationFailureEffect).
    ///
    /// Fails with [`EvaluationError::VariablesMismatch`] when `variables` belong to another environment and with
    /// [`EvaluationError::RequestTypeMismatch`] when the request is not of the message type it was compiled for.
    pub fn evaluate(&self, variables: &Variables<'_>) -> Result<T, EvaluationError> {
        let expected = self.environment.variable_set();
        if variables.set() != expected {
            return Err(EvaluationError::VariablesMismatch {
                expected,
                provided: variables.set(),
            });
        }
        let bindings = self.bindings(variables)?;
        self.execute(bindings)
    }

    fn bindings(
        &self,
        variables: &Variables<'_>,
    ) -> Result<Vec<(&'static str, Value)>, EvaluationError> {
        Ok(match *variables {
            Variables::Claims { claims } => vec![("claims", claims_value(claims))],
            Variables::Tenancy { client, user } => {
                vec![
                    ("client", client_value(client)),
                    ("user", attributes_value(user)),
                ]
            }
            Variables::Call {
                client,
                user,
                tenant,
                request,
                op,
                now,
            } => {
                let mut bindings = vec![
                    ("client", client_value(client)),
                    ("user", attributes_value(user)),
                    ("tenant", Value::from(tenant)),
                    ("op", op_value(op)),
                    ("now", timestamp(now)),
                ];
                if let Some(request) = self.request_binding(request)? {
                    bindings.push(("request", request));
                }
                bindings
            }
            Variables::Scope {
                client,
                user,
                tenant,
                op,
            } => vec![
                ("client", client_value(client)),
                ("user", attributes_value(user)),
                ("tenant", Value::from(tenant)),
                ("op", op_value(op)),
            ],
            Variables::Serve {
                client,
                op,
                group,
                now,
            } => vec![
                ("client", client_value(client)),
                ("op", op_value(op)),
                ("group", group_value(group)),
                ("now", timestamp(now)),
            ],
            Variables::Cancel {
                call,
                caller,
                op,
                now,
            } => vec![
                ("call", call_value(call)),
                ("caller", caller_value(caller)),
                ("op", op_value(op)),
                ("now", timestamp(now)),
            ],
            Variables::Control { control, now } => vec![
                ("control", attributes_value(control)),
                ("now", timestamp(now)),
            ],
        })
    }

    /// `request` is bound only when the expression was compiled against its message type; otherwise the expression
    /// cannot reference it.
    fn request_binding(&self, request: &DynamicMessage) -> Result<Option<Value>, EvaluationError> {
        match self.environment.request_schema() {
            Some(RequestSchema::Message(expected)) => {
                let provided = request.descriptor();
                if provided != *expected {
                    return Err(EvaluationError::RequestTypeMismatch {
                        expected: expected.full_name().to_owned(),
                        provided: provided.full_name().to_owned(),
                    });
                }
                request_value(request).map(Some)
            }
            Some(RequestSchema::Unavailable) | None => Ok(None),
        }
    }

    fn execute(&self, bindings: Vec<(&'static str, Value)>) -> Result<T, EvaluationError> {
        let budget = EvaluationBudget::new(self.iteration_allowance, self.limits.eval_timeout());
        let mut context = Context::with_env(Arc::clone(&self.runtime));
        for (name, value) in bindings {
            context.add_variable_from_value(name, value);
        }
        context.set_interrupt(&budget);
        match self.program.execute(&context) {
            Ok(value) => T::from_cel(value),
            Err(ExecutionError::Interrupted) => Err(match budget.exhaustion() {
                Some(Exhaustion::Cost) => EvaluationError::CostLimitExceeded {
                    limit: self.limits.max_cost(),
                },
                Some(Exhaustion::Time) => EvaluationError::Timeout {
                    limit: self.limits.eval_timeout(),
                },
                None => EvaluationError::Failed {
                    message: ExecutionError::Interrupted.to_string(),
                    source: EvaluationFailure::execution(ExecutionError::Interrupted),
                },
            }),
            Err(error @ (ExecutionError::NoSuchKey(_) | ExecutionError::IndexOutOfBounds(_))) => {
                Err(EvaluationError::MissingValue {
                    message: error.to_string(),
                })
            }
            Err(error) => Err(EvaluationError::Failed {
                message: error.to_string(),
                source: EvaluationFailure::execution(error),
            }),
        }
    }

    /// Evaluates with the empty identities and the `tenant` of a caller nobody identified, for a key that reads nothing else.
    fn for_nobody(&self, tenant: &str) -> AnonymousCallerKey
    where
        T: AsRef<str>,
    {
        let bindings = vec![
            ("client", client_value(&ClientIdentity::default())),
            ("user", attributes_value(&Attributes::default())),
            ("tenant", Value::from(tenant)),
        ];
        match self.execute(bindings) {
            Ok(key) if key.as_ref().is_empty() => AnonymousCallerKey::LeftOut,
            Ok(_) => AnonymousCallerKey::Applied,
            Err(_) => AnonymousCallerKey::Rejected,
        }
    }

    /// Evaluates against a default request (every field at its default) and empty identities.
    fn probe(&self) -> Result<(), CompileError> {
        let client = ClientIdentity::default();
        let user = Attributes::default();
        let now = SystemTime::UNIX_EPOCH;
        let mut bindings = vec![
            ("claims", claims_value(&Claims::default())),
            ("client", client_value(&client)),
            ("user", attributes_value(&user)),
            ("tenant", Value::from("")),
            ("op", empty_op_value()),
            ("now", timestamp(now)),
            ("group", Value::from("")),
            ("call", empty_call_value()),
            ("caller", caller_value(&CallerIdentity::default())),
            ("control", attributes_value(&Attributes::default())),
        ];
        if let Some(RequestSchema::Message(message)) = self.environment.request_schema() {
            bindings.push(("request", default_request_value(message)));
        }
        match self.execute(bindings) {
            Ok(_) | Err(EvaluationError::MissingValue { .. }) => Ok(()),
            Err(error) => Err(CompileError::ProbeFailed {
                message: probe_failure(&error),
                source: Box::new(error),
            }),
        }
    }
}

/// The default request of `message`: every field at its default, whose values are always in range.
#[expect(
    clippy::expect_used,
    reason = "a default request's timestamp and duration fields are in range"
)]
fn default_request_value(message: &MessageDescriptor) -> Value {
    request_value(&DynamicMessage::new(message.clone()))
        .expect("a default request's timestamp and duration fields are in range")
}

fn probe_failure(error: &EvaluationError) -> String {
    match error {
        EvaluationError::Failed { message, .. } => message.clone(),
        EvaluationError::CostLimitExceeded { .. }
        | EvaluationError::Timeout { .. }
        | EvaluationError::VariablesMismatch { .. }
        | EvaluationError::RequestTypeMismatch { .. }
        | EvaluationError::UnexpectedResultType { .. }
        | EvaluationError::MissingValue { .. } => error.to_string(),
    }
}

impl<T> Clone for CompiledExpression<T> {
    fn clone(&self) -> Self {
        Self {
            environment: self.environment.clone(),
            source: self.source.clone(),
            program: Arc::clone(&self.program),
            runtime: Arc::clone(&self.runtime),
            limits: self.limits,
            iteration_allowance: self.iteration_allowance,
            result: PhantomData,
        }
    }
}

impl<T> fmt::Debug for CompiledExpression<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledExpression")
            .field("environment", &self.environment)
            .field("source", &self.source)
            .field("iteration_allowance", &self.iteration_allowance)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for CelCompiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CelCompiler")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "compiler_test.rs"]
mod compiler_test;
