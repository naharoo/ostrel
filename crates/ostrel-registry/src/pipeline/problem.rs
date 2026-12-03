//! The flat form of what a check or push reports: each error and warning as an element path, a wire code and a
//! message, as the Admin API and the CLI show them.

use std::fmt::Display;

use super::{CheckReport, LinkError, NamingError, OwnershipError, PipelineError, PushWarning};
use crate::contract_descriptor::ElementPath;
use crate::contract_ops::OptionsError;

const DESCRIPTOR_SET_INVALID: &str = "DESCRIPTOR_SET_INVALID";
const DESCRIPTOR_SET_UNLINKABLE: &str = "DESCRIPTOR_SET_UNLINKABLE";
const PACKAGE_NOT_IN_SET: &str = "PACKAGE_NOT_IN_SET";
const FORCE_REQUIRES_ADMIN: &str = "FORCE_REQUIRES_ADMIN";
const ADMIN_ONLY: &str = "ADMIN_ONLY";
const NOT_OWNER: &str = "NOT_OWNER";
const PACKAGE_VERSION: &str = "PACKAGE_VERSION";
const GROUP_NAME: &str = "GROUP_NAME";
const QUOTA_NAME_DUPLICATE: &str = "QUOTA_NAME_DUPLICATE";
const OPTIONS_UNDECODABLE: &str = "OPTIONS_UNDECODABLE";
const OPTIONS_UNKNOWN_FIELD: &str = "OPTIONS_UNKNOWN_FIELD";
const OPTIONS_INVALID: &str = "OPTIONS_INVALID";
const VALIDATE_RULE_UNENFORCEABLE: &str = "VALIDATE_RULE_UNENFORCEABLE";
const VALIDATE_RULE_IGNORED: &str = "VALIDATE_RULE_IGNORED";
const CEL_INVALID: &str = "CEL_INVALID";
const CAP_EXCEEDED: &str = "CAP_EXCEEDED";
const NOT_SERVABLE: &str = "NOT_SERVABLE";
const LATEST_REVISION_UNREADABLE: &str = "LATEST_REVISION_UNREADABLE";
const PUSH_CONFLICT: &str = "PUSH_CONFLICT";
const BACKEND_UNAVAILABLE: &str = "BACKEND_UNAVAILABLE";
const INTERNAL: &str = "INTERNAL";

/// One error or warning of a check or push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractProblem {
    /// A descriptor element path, or the requested package for a problem of the whole contract.
    pub path: String,
    /// A semantic or breaking-change rule code, or the code of the step's own problem; never reused.
    pub code: &'static str,
    pub message: String,
}

/// What a failed check or push means for the principal who asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineErrorKind {
    /// The contract is rejected; its problems say why.
    Rejected,
    /// The principal may not check or push the package.
    Denied,
    /// Other pushes kept winning; pushing again may succeed.
    Conflict,
    /// The Backend could not be reached; the request may be repeated.
    Unavailable,
    Internal,
}

impl PipelineError {
    pub fn kind(&self) -> PipelineErrorKind {
        match self {
            Self::Link(_)
            | Self::Naming(_)
            | Self::Options(_)
            | Self::Semantic(_)
            | Self::Cel(_)
            | Self::Caps(_)
            | Self::NotServable(_)
            | Self::Breaking(_)
            | Self::UnreadableLatest(_) => PipelineErrorKind::Rejected,
            Self::Ownership(_) => PipelineErrorKind::Denied,
            Self::Conflict { .. } => PipelineErrorKind::Conflict,
            Self::Backend(error) if error.is_retryable() => PipelineErrorKind::Unavailable,
            Self::Backend(_) => PipelineErrorKind::Internal,
        }
    }

    /// Every problem the failing step found, in its order; never empty. `package` is the requested package, the
    /// path of problems of the whole contract.
    pub fn problems(&self, package: &str) -> Vec<ContractProblem> {
        let whole = |code, message: &dyn Display| ContractProblem::new(package, code, message);
        match self {
            Self::Link(error) => vec![whole(link_code(error), error)],
            Self::Ownership(error) => vec![whole(ownership_code(error), error)],
            Self::Naming(errors) => errors
                .as_slice()
                .iter()
                .map(|error| naming_problem(package, error))
                .collect(),
            Self::Options(errors) => errors.as_slice().iter().map(options_problem).collect(),
            Self::Semantic(errors) => errors
                .errors()
                .iter()
                .map(|violation| {
                    ContractProblem::new(
                        violation.path.as_str(),
                        violation.rule.code(),
                        &violation.message,
                    )
                })
                .collect(),
            Self::Cel(errors) => errors
                .as_slice()
                .iter()
                .map(|error| ContractProblem::new(error.path.as_str(), CEL_INVALID, &error.source))
                .collect(),
            Self::Caps(errors) => {
                errors
                    .as_slice()
                    .iter()
                    .flat_map(|exceeded| {
                        let op = exceeded.op.to_string();
                        exceeded.caps.violations().iter().map(move |violation| {
                            ContractProblem::new(&op, CAP_EXCEEDED, violation)
                        })
                    })
                    .collect()
            }
            Self::NotServable(errors) => errors
                .as_slice()
                .iter()
                .map(|op| ContractProblem::new(op.path.as_str(), NOT_SERVABLE, &op.unservable))
                .collect(),
            Self::Breaking(changes) => changes
                .as_slice()
                .iter()
                .map(|change| {
                    ContractProblem::new(change.path.as_str(), change.rule().code(), &change.kind)
                })
                .collect(),
            Self::UnreadableLatest(_) => vec![whole(LATEST_REVISION_UNREADABLE, self)],
            Self::Conflict { .. } => vec![whole(PUSH_CONFLICT, self)],
            Self::Backend(error) if error.is_retryable() => vec![whole(BACKEND_UNAVAILABLE, self)],
            Self::Backend(_) => vec![whole(INTERNAL, self)],
        }
    }

    /// The warnings a rejection carries: only the semantic step reports warnings with its errors.
    pub fn warnings(&self) -> Vec<ContractProblem> {
        match self {
            Self::Semantic(errors) => errors
                .warnings()
                .iter()
                .map(|violation| PushWarning::Semantic(violation.clone()).problem())
                .collect(),
            Self::Link(_)
            | Self::Ownership(_)
            | Self::Naming(_)
            | Self::Options(_)
            | Self::Cel(_)
            | Self::Caps(_)
            | Self::NotServable(_)
            | Self::Breaking(_)
            | Self::UnreadableLatest(_)
            | Self::Conflict { .. }
            | Self::Backend(_) => Vec::new(),
        }
    }
}

impl PushWarning {
    pub fn problem(&self) -> ContractProblem {
        match self {
            Self::Semantic(violation) => ContractProblem::new(
                violation.path.as_str(),
                violation.rule.code(),
                &violation.message,
            ),
            Self::ValidateRuleIgnored(ignored) => ContractProblem::new(
                ignored.path.as_str(),
                VALIDATE_RULE_IGNORED,
                &after_path(&ignored.path, ignored),
            ),
        }
    }
}

impl CheckReport {
    /// The warnings, in report order.
    pub fn warning_problems(&self) -> Vec<ContractProblem> {
        self.warnings.iter().map(PushWarning::problem).collect()
    }
}

impl ContractProblem {
    fn new(path: &str, code: &'static str, message: &dyn Display) -> Self {
        Self {
            path: path.to_owned(),
            code,
            message: message.to_string(),
        }
    }
}

fn link_code(error: &LinkError) -> &'static str {
    match error {
        LinkError::Canonical(_) => DESCRIPTOR_SET_INVALID,
        LinkError::Unlinkable { .. } => DESCRIPTOR_SET_UNLINKABLE,
        LinkError::PackageNotInSet { .. } => PACKAGE_NOT_IN_SET,
    }
}

fn ownership_code(error: &OwnershipError) -> &'static str {
    match error {
        OwnershipError::ForceRequiresAdmin { .. } => FORCE_REQUIRES_ADMIN,
        OwnershipError::AdminOnly { .. } => ADMIN_ONLY,
        OwnershipError::NotOwner { .. } => NOT_OWNER,
    }
}

fn naming_problem(package: &str, error: &NamingError) -> ContractProblem {
    match error {
        NamingError::PackageVersion { source, .. } => {
            ContractProblem::new(package, PACKAGE_VERSION, source)
        }
        NamingError::GroupName { path, .. } => {
            ContractProblem::new(path.as_str(), GROUP_NAME, &after_path(path, error))
        }
        NamingError::DuplicateQuotaName { path, .. } => ContractProblem::new(
            path.as_str(),
            QUOTA_NAME_DUPLICATE,
            &after_path(path, error),
        ),
    }
}

fn options_problem(error: &OptionsError) -> ContractProblem {
    match error {
        OptionsError::Undecodable { path, .. } => {
            ContractProblem::new(path.as_str(), OPTIONS_UNDECODABLE, &after_path(path, error))
        }
        OptionsError::UnknownField { path } => ContractProblem::new(
            path.as_str(),
            OPTIONS_UNKNOWN_FIELD,
            &after_path(path, error),
        ),
        OptionsError::Invalid { op, source } => {
            ContractProblem::new(&op.to_string(), OPTIONS_INVALID, source)
        }
        OptionsError::ValidateRule(rule) => {
            ContractProblem::new(rule.path.as_str(), VALIDATE_RULE_UNENFORCEABLE, &rule.kind)
        }
    }
}

/// The message of an error whose text starts with its own path, without that path.
fn after_path(path: &ElementPath, error: &dyn Display) -> String {
    let text = error.to_string();
    text.strip_prefix(path.as_str())
        .and_then(|rest| rest.strip_prefix(": "))
        .map(str::to_owned)
        .unwrap_or(text)
}

#[cfg(test)]
#[path = "problem_test.rs"]
mod problem_test;
