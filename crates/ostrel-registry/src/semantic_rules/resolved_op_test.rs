use ostrel_gateway_proto::ostrel::Delivery;

use super::*;
use crate::op_policy::builtin_policy;
use crate::semantic_rules::test_contracts::{fixture_method, from_op};

#[test]
fn only_request_response_is_not_streaming() {
    let policy = builtin_policy();
    let streaming: Vec<(&str, bool)> = ["Create", "Watch", "Upload", "Chat"]
        .into_iter()
        .map(|name| {
            let method = fixture_method(name);
            (name, ResolvedOp::new(&method, &policy).is_streaming())
        })
        .collect();

    assert_eq!(
        streaming,
        [
            ("Create", false),
            ("Watch", true),
            ("Upload", true),
            ("Chat", true)
        ]
    );
}

#[test]
fn violation_points_at_the_layer_that_supplied_the_field() {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.delivery = from_op(Delivery::AtLeastOnce);
    let op = ResolvedOp::new(&method, &policy);

    let violation = op.violation(
        SemanticRule::AloRequiresIdempotency,
        "delivery",
        policy.delivery.source,
        "why".to_owned(),
    );

    assert_eq!(
        violation,
        SemanticViolation {
            rule: SemanticRule::AloRequiresIdempotency,
            path: ElementPath::option(&method, "delivery", SourceLayer::Op),
            message: "why".to_owned(),
        }
    );
    assert_eq!(op.method(), &method);
    assert_eq!(op.policy(), &policy);
}
