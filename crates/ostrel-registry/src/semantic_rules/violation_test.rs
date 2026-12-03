use super::*;
use crate::op_policy::SourceLayer;
use crate::semantic_rules::test_contracts::fixture_method;

fn violation(rule: SemanticRule) -> SemanticViolation {
    SemanticViolation {
        rule,
        path: ElementPath::option(&fixture_method("Create"), "delivery", SourceLayer::Op),
        message: "the reason".to_owned(),
    }
}

#[test]
fn violation_displays_path_code_and_message() {
    assert_eq!(
        violation(SemanticRule::AloRequiresUnary).to_string(),
        "acme.orders.v1.Orders/Create#ostrel.op.delivery: ALO_REQUIRES_UNARY: the reason"
    );
}

#[test]
fn violation_has_the_severity_of_its_rule() {
    assert_eq!(
        violation(SemanticRule::TokenForward).severity(),
        Severity::Warning
    );
    assert_eq!(
        violation(SemanticRule::StreamAlo).severity(),
        Severity::Error
    );
}

#[test]
fn instead_shows_a_present_value() {
    assert_eq!(instead(Some(0)), "not 0");
}

#[test]
fn instead_shows_an_absent_value_as_unset() {
    assert_eq!(instead(None::<u32>), "but it is unset");
}
