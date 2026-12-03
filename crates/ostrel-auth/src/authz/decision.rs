use crate::cel::EvaluationError;

/// Whether a party may do what it asked. Every denial is answered `REJECTED/PERMISSION_DENIED`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthzDecision {
    Allow,
    Deny(Denial),
}

/// Why a party was denied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Denial {
    /// The rule evaluated to `false`.
    RuleNotSatisfied,
    /// The rule could not be evaluated; to be logged at WARN with the call id and the rule.
    EvaluationFailed(EvaluationError),
    /// The caller has neither a client id nor a dedup scope, so it cannot attach to or cancel any call.
    AnonymousCaller,
    /// The attach rule: the caller neither created the call nor shares its non-empty dedup scope.
    NotCreatingClientNorSameScope,
}

impl AuthzDecision {
    pub(super) fn from_evaluation(evaluation: Result<bool, EvaluationError>) -> Self {
        match evaluation {
            Ok(true) => Self::Allow,
            Ok(false) => Self::Deny(Denial::RuleNotSatisfied),
            Err(error) => Self::Deny(Denial::EvaluationFailed(error)),
        }
    }
}

#[cfg(test)]
#[path = "decision_test.rs"]
mod decision_test;
