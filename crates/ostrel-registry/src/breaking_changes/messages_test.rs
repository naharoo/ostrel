use super::*;
use crate::breaking_changes::test_support::path;
use crate::breaking_changes::{
    BreakingChange, BreakingChangeKind, FieldCardinality, FieldType, OneofMembership, ScalarType,
};
use crate::contract_descriptor::test_support::{ORDERS_FILE, orders_pool, pool_of};

const ORDER: &str = "acme.orders.v1.Order";

/// The changes of message `Order` from the `old` to the `new` file body.
fn order_changes(old: &str, new: &str) -> Vec<BreakingChange> {
    let old_pool = orders_pool(old);
    let new_pool = orders_pool(new);
    message_changes(
        &old_pool.get_message_by_name(ORDER).unwrap(),
        new_pool.get_message_by_name(ORDER).as_ref(),
    )
}

fn change(at: &str, kind: BreakingChangeKind) -> BreakingChange {
    BreakingChange {
        path: path(at),
        kind,
    }
}

#[test]
fn unchanged_message_has_no_changes() {
    let body = r#"
message Order {
  string id = 1;
  repeated string tags = 2;
  map<string, int32> counts = 3;
  optional string coupon = 4;
  oneof payment { string card = 5; string invoice = 6; }
  reserved 9, 20 to 30;
  reserved "legacy";
}
"#;

    assert_eq!(order_changes(body, body), Vec::new());
}

#[test]
fn deleted_message_is_message_deleted() {
    let old_pool = orders_pool("message Order { string id = 1; }");
    let new_pool = orders_pool("message Other { string id = 1; }");

    assert_eq!(
        message_changes(&old_pool.get_message_by_name(ORDER).unwrap(), None),
        vec![change(ORDER, BreakingChangeKind::MessageDeleted)]
    );
    assert_eq!(new_pool.get_message_by_name(ORDER), None);
}

#[test]
fn deleted_field_without_reservation_is_field_deleted() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 2; }",
            "message Order { string id = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldDeleted { number: 2 }
        )]
    );
}

#[test]
fn deleted_field_with_its_number_and_name_reserved_is_allowed() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 2; }",
            "message Order { string id = 1; reserved 2; reserved \"note\"; }"
        ),
        Vec::new()
    );
}

#[test]
fn deleted_field_with_its_number_in_a_reserved_range_and_its_name_reserved_is_allowed() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 7; }",
            "message Order { string id = 1; reserved 5 to 9; reserved \"note\"; }"
        ),
        Vec::new()
    );
}

#[test]
fn deleted_field_with_only_its_number_reserved_is_field_deleted() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 2; }",
            "message Order { string id = 1; reserved 2; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldDeleted { number: 2 }
        )]
    );
}

#[test]
fn deleted_field_with_only_its_number_in_a_reserved_range_is_field_deleted() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 7; }",
            "message Order { string id = 1; reserved 5 to 9; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldDeleted { number: 7 }
        )]
    );
}

#[test]
fn deleted_field_with_only_its_name_reserved_is_field_deleted() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 2; }",
            "message Order { string id = 1; reserved \"note\"; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldDeleted { number: 2 }
        )]
    );
}

#[test]
fn deleted_field_with_its_number_just_outside_a_reserved_range_is_field_deleted() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 10; }",
            "message Order { string id = 1; reserved 5 to 9; reserved \"note\"; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldDeleted { number: 10 }
        )]
    );
}

#[test]
fn deleted_field_with_another_name_reserved_is_field_deleted() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 2; }",
            "message Order { string id = 1; reserved 2; reserved \"notes\"; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldDeleted { number: 2 }
        )]
    );
}

#[test]
fn field_using_a_number_reserved_before_is_field_number_reused() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; reserved 2; }",
            "message Order { string id = 1; string note = 2; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldNumberReused { number: 2 }
        )]
    );
}

#[test]
fn field_using_a_number_of_a_reserved_range_is_field_number_reused() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; reserved 5 to max; }",
            "message Order { string id = 1; string note = 536870911; }"
        ),
        vec![change(
            "acme.orders.v1.Order.note",
            BreakingChangeKind::FieldNumberReused {
                number: 536_870_911
            }
        )]
    );
}

#[test]
fn field_added_with_a_new_number_is_allowed() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; reserved 2; }",
            "message Order { string id = 1; reserved 2; string note = 3; }"
        ),
        Vec::new()
    );
}

#[test]
fn changed_scalar_type_is_field_type_changed() {
    assert_eq!(
        order_changes(
            "message Order { int32 count = 1; }",
            "message Order { int64 count = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.count",
            BreakingChangeKind::FieldTypeChanged {
                old: FieldType::Scalar(ScalarType::Int32),
                new: FieldType::Scalar(ScalarType::Int64),
            }
        )]
    );
}

#[test]
fn changed_message_type_is_field_type_changed() {
    assert_eq!(
        order_changes(
            "message A {} message B {} message Order { A item = 1; }",
            "message A {} message B {} message Order { B item = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.item",
            BreakingChangeKind::FieldTypeChanged {
                old: FieldType::Message("acme.orders.v1.A".to_owned()),
                new: FieldType::Message("acme.orders.v1.B".to_owned()),
            }
        )]
    );
}

#[test]
fn changed_enum_type_is_field_type_changed() {
    assert_eq!(
        order_changes(
            "enum A { A_X = 0; } enum B { B_X = 0; } message Order { A state = 1; }",
            "enum A { A_X = 0; } enum B { B_X = 0; } message Order { B state = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.state",
            BreakingChangeKind::FieldTypeChanged {
                old: FieldType::Enum("acme.orders.v1.A".to_owned()),
                new: FieldType::Enum("acme.orders.v1.B".to_owned()),
            }
        )]
    );
}

#[test]
fn changed_map_value_type_is_field_type_changed() {
    assert_eq!(
        order_changes(
            "message Order { map<string, int32> counts = 1; }",
            "message Order { map<string, int64> counts = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.counts",
            BreakingChangeKind::FieldTypeChanged {
                old: FieldType::Map {
                    key: Box::new(FieldType::Scalar(ScalarType::String)),
                    value: Box::new(FieldType::Scalar(ScalarType::Int32)),
                },
                new: FieldType::Map {
                    key: Box::new(FieldType::Scalar(ScalarType::String)),
                    value: Box::new(FieldType::Scalar(ScalarType::Int64)),
                },
            }
        )]
    );
}

#[test]
fn singular_to_repeated_is_field_cardinality_changed() {
    assert_eq!(
        order_changes(
            "message Order { string tag = 1; }",
            "message Order { repeated string tag = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.tag",
            BreakingChangeKind::FieldCardinalityChanged {
                old: FieldCardinality::Singular,
                new: FieldCardinality::Repeated,
            }
        )]
    );
}

#[test]
fn adding_optional_is_field_cardinality_changed() {
    assert_eq!(
        order_changes(
            "message Order { string coupon = 1; }",
            "message Order { optional string coupon = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.coupon",
            BreakingChangeKind::FieldCardinalityChanged {
                old: FieldCardinality::Singular,
                new: FieldCardinality::Optional,
            }
        )]
    );
}

#[test]
fn removing_optional_is_field_cardinality_changed() {
    assert_eq!(
        order_changes(
            "message Order { optional string coupon = 1; }",
            "message Order { string coupon = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.coupon",
            BreakingChangeKind::FieldCardinalityChanged {
                old: FieldCardinality::Optional,
                new: FieldCardinality::Singular,
            }
        )]
    );
}

#[test]
fn map_to_repeated_entries_is_field_type_and_cardinality_changed() {
    assert_eq!(
        order_changes(
            "message Order { map<string, string> tags = 1; }",
            "message Tag { string key = 1; string value = 2; } message Order { repeated Tag tags = 1; }"
        ),
        vec![
            change(
                "acme.orders.v1.Order.tags",
                BreakingChangeKind::FieldTypeChanged {
                    old: FieldType::Map {
                        key: Box::new(FieldType::Scalar(ScalarType::String)),
                        value: Box::new(FieldType::Scalar(ScalarType::String)),
                    },
                    new: FieldType::Message("acme.orders.v1.Tag".to_owned()),
                }
            ),
            change(
                "acme.orders.v1.Order.tags",
                BreakingChangeKind::FieldCardinalityChanged {
                    old: FieldCardinality::Map,
                    new: FieldCardinality::Repeated,
                }
            ),
        ]
    );
}

#[test]
fn renamed_field_is_field_name_changed() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; }",
            "message Order { string order_id = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.order_id",
            BreakingChangeKind::FieldNameChanged {
                old_name: "id".to_owned(),
                old_json_name: "id".to_owned(),
                new_name: "order_id".to_owned(),
                new_json_name: "orderId".to_owned(),
            }
        )]
    );
}

#[test]
fn changed_json_name_alone_is_field_name_changed() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; }",
            "message Order { string id = 1 [json_name = \"identifier\"]; }"
        ),
        vec![change(
            "acme.orders.v1.Order.id",
            BreakingChangeKind::FieldNameChanged {
                old_name: "id".to_owned(),
                old_json_name: "id".to_owned(),
                new_name: "id".to_owned(),
                new_json_name: "identifier".to_owned(),
            }
        )]
    );
}

#[test]
fn moving_a_field_into_a_oneof_is_field_oneof_changed() {
    assert_eq!(
        order_changes(
            "message Order { optional string card = 1; }",
            "message Order { oneof payment { string card = 1; } }"
        ),
        vec![change(
            "acme.orders.v1.Order.card",
            BreakingChangeKind::FieldOneofChanged {
                old: OneofMembership::Outside,
                new: OneofMembership::Member("payment".to_owned()),
            }
        )]
    );
}

#[test]
fn moving_a_field_out_of_a_oneof_is_field_oneof_changed() {
    assert_eq!(
        order_changes(
            "message Order { oneof payment { string card = 1; } }",
            "message Order { optional string card = 1; }"
        ),
        vec![change(
            "acme.orders.v1.Order.card",
            BreakingChangeKind::FieldOneofChanged {
                old: OneofMembership::Member("payment".to_owned()),
                new: OneofMembership::Outside,
            }
        )]
    );
}

#[test]
fn moving_a_field_between_oneofs_is_field_oneof_changed() {
    assert_eq!(
        order_changes(
            "message Order { oneof payment { string card = 1; } oneof billing { string iban = 2; } }",
            "message Order { oneof payment { string iban = 2; } oneof billing { string card = 1; } }"
        ),
        vec![
            change(
                "acme.orders.v1.Order.card",
                BreakingChangeKind::FieldOneofChanged {
                    old: OneofMembership::Member("payment".to_owned()),
                    new: OneofMembership::Member("billing".to_owned()),
                }
            ),
            change(
                "acme.orders.v1.Order.iban",
                BreakingChangeKind::FieldOneofChanged {
                    old: OneofMembership::Member("billing".to_owned()),
                    new: OneofMembership::Member("payment".to_owned()),
                }
            ),
        ]
    );
}

#[test]
fn moving_a_singular_scalar_into_a_oneof_also_changes_its_presence() {
    assert_eq!(
        order_changes(
            "message Order { string card = 1; }",
            "message Order { oneof payment { string card = 1; } }"
        ),
        vec![
            change(
                "acme.orders.v1.Order.card",
                BreakingChangeKind::FieldCardinalityChanged {
                    old: FieldCardinality::Singular,
                    new: FieldCardinality::Optional,
                }
            ),
            change(
                "acme.orders.v1.Order.card",
                BreakingChangeKind::FieldOneofChanged {
                    old: OneofMembership::Outside,
                    new: OneofMembership::Member("payment".to_owned()),
                }
            ),
        ]
    );
}

#[test]
fn one_field_with_several_changes_reports_each_in_rule_order() {
    assert_eq!(
        order_changes(
            "message Order { int32 count = 1; }",
            "message Order { repeated string amount = 1; }"
        ),
        vec![
            change(
                "acme.orders.v1.Order.amount",
                BreakingChangeKind::FieldNameChanged {
                    old_name: "count".to_owned(),
                    old_json_name: "count".to_owned(),
                    new_name: "amount".to_owned(),
                    new_json_name: "amount".to_owned(),
                }
            ),
            change(
                "acme.orders.v1.Order.amount",
                BreakingChangeKind::FieldTypeChanged {
                    old: FieldType::Scalar(ScalarType::Int32),
                    new: FieldType::Scalar(ScalarType::String),
                }
            ),
            change(
                "acme.orders.v1.Order.amount",
                BreakingChangeKind::FieldCardinalityChanged {
                    old: FieldCardinality::Singular,
                    new: FieldCardinality::Repeated,
                }
            ),
        ]
    );
}

#[test]
fn reordering_and_adding_fields_is_allowed() {
    assert_eq!(
        order_changes(
            "message Order { string id = 1; string note = 2; }",
            "message Order { string note = 2; string extra = 3; string id = 1; }"
        ),
        Vec::new()
    );
}

#[test]
fn every_deleted_field_is_reported_in_declaration_order() {
    assert_eq!(
        order_changes(
            "message Order { string b = 2; string a = 1; string c = 3; }",
            "message Order { string c = 3; }"
        ),
        vec![
            change(
                "acme.orders.v1.Order.b",
                BreakingChangeKind::FieldDeleted { number: 2 }
            ),
            change(
                "acme.orders.v1.Order.a",
                BreakingChangeKind::FieldDeleted { number: 1 }
            ),
        ]
    );
}

#[test]
fn proto2_required_to_optional_is_field_cardinality_changed() {
    let source = |label: &str| {
        format!(
            "syntax = \"proto2\";\npackage acme.orders.v1;\nmessage Order {{ {label} string id = 1; }}\n"
        )
    };
    let old_pool = pool_of(&[(ORDERS_FILE, &source("required"))]);
    let new_pool = pool_of(&[(ORDERS_FILE, &source("optional"))]);

    assert_eq!(
        message_changes(
            &old_pool.get_message_by_name(ORDER).unwrap(),
            new_pool.get_message_by_name(ORDER).as_ref(),
        ),
        vec![change(
            "acme.orders.v1.Order.id",
            BreakingChangeKind::FieldCardinalityChanged {
                old: FieldCardinality::Required,
                new: FieldCardinality::Optional,
            }
        )]
    );
}
