use crate::cel::EvaluationFailure;

use super::*;

#[test]
fn a_true_rule_allows() {
    assert_eq!(
        AuthzDecision::from_evaluation(Ok(true)),
        AuthzDecision::Allow
    );
}

#[test]
fn a_false_rule_denies_as_not_satisfied() {
    assert_eq!(
        AuthzDecision::from_evaluation(Ok(false)),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn an_evaluation_error_denies_with_the_error() {
    let error = EvaluationError::Failed {
        message: "Division by zero of Int(1)".to_owned(),
        source: EvaluationFailure::invalid_value("Division by zero of Int(1)"),
    };

    assert_eq!(
        AuthzDecision::from_evaluation(Err(error.clone())),
        AuthzDecision::Deny(Denial::EvaluationFailed(error))
    );
}
