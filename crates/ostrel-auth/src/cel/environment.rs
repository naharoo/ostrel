use std::fmt;

use prost_reflect::MessageDescriptor;

/// The message type `request` is checked against, when it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestSchema {
    Message(MessageDescriptor),
    /// No op is in sight (a config default such as `auth.authz.default_call`): referencing `request` is a compile
    /// error.
    Unavailable,
}

/// Where an expression appears; decides its variables, its result type and what an evaluation error means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CelEnvironment {
    /// A user or control issuer's `attributes` mapping.
    AttributeMapping,
    /// A federation entry's `condition`.
    FederationCondition,
    /// A federation entry's `client_id`.
    FederationClientId,
    /// `tenancy.tenant`.
    Tenant,
    /// `authz.call` and `auth.authz.default_call`.
    AuthzCall(RequestSchema),
    /// `group_selection.target`.
    GroupTarget(RequestSchema),
    /// A quota's `key`.
    QuotaKey(RequestSchema),
    /// `idempotency.scope` and the default scope.
    Scope,
    /// `authz.serve` and `auth.authz.default_serve`.
    AuthzServe,
    /// `authz.cancel` and `auth.authz.default_cancel`.
    AuthzCancel,
    /// A control role under `auth.control.roles`.
    ControlRole,
    /// A `registry.ownership` entry's `allow`.
    RegistryOwnership,
}

/// The variables of an environment, as a closed set: an expression is evaluated with exactly these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableSet {
    Claims,
    Tenancy,
    Call,
    Scope,
    Serve,
    Cancel,
    Control,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variable {
    Claims,
    Client,
    User,
    Tenant,
    Request,
    Op,
    Now,
    Group,
    Call,
    Caller,
    Control,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultType {
    Bool,
    String,
    /// An attribute value: a string, a list of strings, a bool or an int.
    Attribute,
}

/// What a runtime evaluation error means for the decision the expression feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvaluationFailureEffect {
    /// Not granted: `REJECTED/PERMISSION_DENIED` for authorization rules, no role, no ownership.
    Deny,
    /// `REJECTED/INVALID_ARGUMENT`.
    RejectInvalidArgument,
    /// The attribute is left out of the attribute set.
    AttributeAbsent,
    /// The client assertion is refused (`invalid_client`).
    RejectClientAssertion,
}

impl CelEnvironment {
    pub fn variable_set(&self) -> VariableSet {
        match self {
            Self::AttributeMapping | Self::FederationCondition | Self::FederationClientId => {
                VariableSet::Claims
            }
            Self::Tenant => VariableSet::Tenancy,
            Self::AuthzCall(_) | Self::GroupTarget(_) | Self::QuotaKey(_) => VariableSet::Call,
            Self::Scope => VariableSet::Scope,
            Self::AuthzServe => VariableSet::Serve,
            Self::AuthzCancel => VariableSet::Cancel,
            Self::ControlRole | Self::RegistryOwnership => VariableSet::Control,
        }
    }

    pub fn result_type(&self) -> ResultType {
        match self {
            Self::AttributeMapping => ResultType::Attribute,
            Self::FederationClientId
            | Self::Tenant
            | Self::GroupTarget(_)
            | Self::QuotaKey(_)
            | Self::Scope => ResultType::String,
            Self::FederationCondition
            | Self::AuthzCall(_)
            | Self::AuthzServe
            | Self::AuthzCancel
            | Self::ControlRole
            | Self::RegistryOwnership => ResultType::Bool,
        }
    }

    pub fn evaluation_failure_effect(&self) -> EvaluationFailureEffect {
        match self {
            Self::AuthzCall(_)
            | Self::AuthzServe
            | Self::AuthzCancel
            | Self::ControlRole
            | Self::RegistryOwnership => EvaluationFailureEffect::Deny,
            Self::Tenant | Self::GroupTarget(_) | Self::QuotaKey(_) | Self::Scope => {
                EvaluationFailureEffect::RejectInvalidArgument
            }
            Self::AttributeMapping => EvaluationFailureEffect::AttributeAbsent,
            Self::FederationCondition | Self::FederationClientId => {
                EvaluationFailureEffect::RejectClientAssertion
            }
        }
    }

    /// Whether expressions of this environment can come from a contract's IDL options.
    pub fn is_contract_environment(&self) -> bool {
        match self {
            Self::AuthzCall(_)
            | Self::GroupTarget(_)
            | Self::QuotaKey(_)
            | Self::Scope
            | Self::AuthzServe
            | Self::AuthzCancel => true,
            Self::AttributeMapping
            | Self::FederationCondition
            | Self::FederationClientId
            | Self::Tenant
            | Self::ControlRole
            | Self::RegistryOwnership => false,
        }
    }

    pub(crate) fn request_schema(&self) -> Option<&RequestSchema> {
        match self {
            Self::AuthzCall(schema) | Self::GroupTarget(schema) | Self::QuotaKey(schema) => {
                Some(schema)
            }
            Self::AttributeMapping
            | Self::FederationCondition
            | Self::FederationClientId
            | Self::Tenant
            | Self::Scope
            | Self::AuthzServe
            | Self::AuthzCancel
            | Self::ControlRole
            | Self::RegistryOwnership => None,
        }
    }
}

impl VariableSet {
    pub fn variables(self) -> &'static [Variable] {
        match self {
            Self::Claims => &[Variable::Claims],
            Self::Tenancy => &[Variable::Client, Variable::User],
            Self::Call => &[
                Variable::Client,
                Variable::User,
                Variable::Tenant,
                Variable::Request,
                Variable::Op,
                Variable::Now,
            ],
            Self::Scope => &[
                Variable::Client,
                Variable::User,
                Variable::Tenant,
                Variable::Op,
            ],
            Self::Serve => &[
                Variable::Client,
                Variable::Op,
                Variable::Group,
                Variable::Now,
            ],
            Self::Cancel => &[
                Variable::Call,
                Variable::Caller,
                Variable::Op,
                Variable::Now,
            ],
            Self::Control => &[Variable::Control, Variable::Now],
        }
    }

    pub(crate) fn variable_named(self, name: &str) -> Option<Variable> {
        self.variables()
            .iter()
            .copied()
            .find(|variable| variable.name() == name)
    }
}

impl Variable {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claims => "claims",
            Self::Client => "client",
            Self::User => "user",
            Self::Tenant => "tenant",
            Self::Request => "request",
            Self::Op => "op",
            Self::Now => "now",
            Self::Group => "group",
            Self::Call => "call",
            Self::Caller => "caller",
            Self::Control => "control",
        }
    }
}

impl fmt::Display for ResultType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bool => "bool",
            Self::String => "string",
            Self::Attribute => "attribute",
        })
    }
}

#[cfg(test)]
#[path = "environment_test.rs"]
mod environment_test;
