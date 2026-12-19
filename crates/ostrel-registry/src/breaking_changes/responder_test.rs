use ostrel_gateway_proto::identifiers::OpId;

use super::*;
use crate::breaking_changes::test_support::{contract, path};
use crate::breaking_changes::{BreakingChange, BreakingChangeKind, FieldType, ScalarType};
use crate::contract_descriptor::test_support::op;

const CREATE: &str = "acme.orders.v1.Orders/Create";

const BASE: &str = r"
message Order { string id = 1; }
service Orders { rpc Create(Order) returns (Order); }
";

fn check(latest: &str, responder: &str, registered: &[OpId]) -> Result<(), IncompatibleContract> {
    check_responder_compatibility(&contract(latest), &contract(responder), registered)
}

#[test]
fn identical_contract_is_compatible() {
    assert_eq!(check(BASE, BASE, &[op(CREATE)]), Ok(()));
}

#[test]
fn older_revision_without_a_later_addition_is_compatible() {
    let latest = r"
message Order { string id = 1; string note = 2; }
service Orders { rpc Create(Order) returns (Order); }
";

    assert_eq!(check(latest, BASE, &[op(CREATE)]), Ok(()));
}

#[test]
fn newer_additive_revision_is_compatible() {
    let responder = r"
message Order { string id = 1; string note = 2; }
service Orders {
  rpc Create(Order) returns (Order);
  rpc Cancel(Order) returns (Order);
}
";

    assert_eq!(check(BASE, responder, &[op(CREATE)]), Ok(()));
}

#[test]
fn compatible_in_one_direction_only_is_enough() {
    let latest = r#"
message Order { string id = 1; reserved 2; reserved "note"; }
service Orders { rpc Create(Order) returns (Order); }
"#;
    let responder = r"
message Order { string id = 1; string note = 2; }
service Orders { rpc Create(Order) returns (Order); }
";

    assert_eq!(check(latest, responder, &[op(CREATE)]), Ok(()));
}

#[test]
fn op_removed_from_the_latest_revision_but_not_registered_is_compatible() {
    let responder = r"
message Order { string id = 1; }
service Orders {
  rpc Create(Order) returns (Order);
  rpc Cancel(Order) returns (Order);
}
";

    assert_eq!(check(BASE, responder, &[op(CREATE)]), Ok(()));
    assert_eq!(check(responder, BASE, &[op(CREATE)]), Ok(()));
}

#[test]
fn registered_op_missing_from_the_latest_revision_is_incompatible() {
    let responder = r"
message Order { string id = 1; }
service Orders {
  rpc Create(Order) returns (Order);
  rpc Cancel(Order) returns (Order);
}
";
    let cancel = op("acme.orders.v1.Orders/Cancel");

    let incompatible = check(BASE, responder, &[op(CREATE), cancel.clone()]).unwrap_err();

    assert_eq!(
        incompatible.violations(),
        [ResponderViolation::OpNotInLatest(cancel)].as_slice()
    );
}

#[test]
fn registered_op_missing_from_the_responder_contract_is_incompatible() {
    let latest = r"
message Order { string id = 1; }
service Orders {
  rpc Create(Order) returns (Order);
  rpc Cancel(Order) returns (Order);
}
";
    let cancel = op("acme.orders.v1.Orders/Cancel");

    let incompatible = check(latest, BASE, std::slice::from_ref(&cancel)).unwrap_err();

    assert_eq!(
        incompatible.violations(),
        [ResponderViolation::OpNotInResponder(cancel)].as_slice()
    );
}

#[test]
fn breaking_in_both_directions_reports_the_changes_of_both() {
    let responder = r"
message Order { int64 id = 1; }
service Orders { rpc Create(Order) returns (Order); }
";
    let to_latest = BreakingChange {
        path: path("acme.orders.v1.Order.id"),
        kind: BreakingChangeKind::FieldTypeChanged {
            old: FieldType::Scalar(ScalarType::Int64),
            new: FieldType::Scalar(ScalarType::String),
        },
    };
    let to_responder = BreakingChange {
        path: path("acme.orders.v1.Order.id"),
        kind: BreakingChangeKind::FieldTypeChanged {
            old: FieldType::Scalar(ScalarType::String),
            new: FieldType::Scalar(ScalarType::Int64),
        },
    };

    let incompatible = check(BASE, responder, &[op(CREATE)]).unwrap_err();

    assert_eq!(
        incompatible.violations(),
        [
            ResponderViolation::BreakingAsOlder(to_latest),
            ResponderViolation::BreakingAsNewer(to_responder),
        ]
        .as_slice()
    );
}

#[test]
fn different_request_types_are_incompatible_in_both_directions() {
    let latest = r"
message Order { string id = 1; }
message Other { string id = 1; }
service Orders { rpc Create(Order) returns (Order); }
";
    let responder = r"
message Order { string id = 1; }
message Other { string id = 1; }
service Orders { rpc Create(Other) returns (Order); }
";
    let types_changed = |old: &str, new: &str| BreakingChange {
        path: path(CREATE),
        kind: BreakingChangeKind::RpcTypesChanged {
            old_request: old.to_owned(),
            old_response: "acme.orders.v1.Order".to_owned(),
            new_request: new.to_owned(),
            new_response: "acme.orders.v1.Order".to_owned(),
        },
    };

    let incompatible = check(latest, responder, &[op(CREATE)]).unwrap_err();

    assert_eq!(
        incompatible.violations(),
        [
            ResponderViolation::BreakingAsOlder(types_changed(
                "acme.orders.v1.Other",
                "acme.orders.v1.Order"
            )),
            ResponderViolation::BreakingAsNewer(types_changed(
                "acme.orders.v1.Order",
                "acme.orders.v1.Other"
            )),
        ]
        .as_slice()
    );
}

#[test]
fn different_exchange_patterns_are_incompatible() {
    let responder = r"
message Order { string id = 1; }
service Orders { rpc Create(Order) returns (stream Order); }
";

    let incompatible = check(BASE, responder, &[op(CREATE)]).unwrap_err();

    assert_eq!(
        incompatible
            .violations()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        vec![
            "as an older revision: EXCHANGE_PATTERN_CHANGED at acme.orders.v1.Orders/Create: \
             the exchange pattern changed from REQUEST_STREAM to REQUEST_RESPONSE",
            "as a newer revision: EXCHANGE_PATTERN_CHANGED at acme.orders.v1.Orders/Create: \
             the exchange pattern changed from REQUEST_RESPONSE to REQUEST_STREAM",
        ]
    );
}

#[test]
fn missing_ops_and_breaking_changes_are_reported_together() {
    let responder = r"
message Order { int64 id = 1; }
service Orders {
  rpc Create(Order) returns (Order);
  rpc Cancel(Order) returns (Order);
}
";
    let cancel = op("acme.orders.v1.Orders/Cancel");

    let incompatible = check(BASE, responder, &[op(CREATE), cancel]).unwrap_err();

    assert_eq!(
        incompatible
            .violations()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        vec![
            "op acme.orders.v1.Orders/Cancel is not in the latest revision".to_owned(),
            "as an older revision: FIELD_TYPE_CHANGED at acme.orders.v1.Order.id: the field \
             type changed from int64 to string"
                .to_owned(),
            "as a newer revision: FIELD_TYPE_CHANGED at acme.orders.v1.Order.id: the field \
             type changed from string to int64"
                .to_owned(),
        ]
    );
}

#[test]
fn missing_op_is_reported_even_when_the_contracts_are_otherwise_compatible() {
    let latest = r"
message Order { string id = 1; }
service Orders {
  rpc Create(Order) returns (Order);
  rpc Cancel(Order) returns (Order);
}
";

    let incompatible = check(latest, BASE, &[op("acme.orders.v1.Orders/Cancel")]).unwrap_err();

    assert_eq!(
        incompatible.to_string(),
        "incompatible contract: op acme.orders.v1.Orders/Cancel is not in the responder's \
         contract"
    );
}
