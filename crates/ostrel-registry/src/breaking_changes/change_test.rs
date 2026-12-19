use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::*;
use crate::breaking_changes::test_support::path;
use crate::breaking_changes::{FieldCardinality, FieldType, OneofMembership, ScalarType};

fn every_kind() -> Vec<BreakingChangeKind> {
    vec![
        BreakingChangeKind::MessageDeleted,
        BreakingChangeKind::FieldDeleted { number: 2 },
        BreakingChangeKind::FieldNumberReused { number: 3 },
        BreakingChangeKind::FieldTypeChanged {
            old: FieldType::Scalar(ScalarType::Int32),
            new: FieldType::Scalar(ScalarType::String),
        },
        BreakingChangeKind::FieldCardinalityChanged {
            old: FieldCardinality::Singular,
            new: FieldCardinality::Repeated,
        },
        BreakingChangeKind::FieldNameChanged {
            old_name: "id".to_owned(),
            old_json_name: "id".to_owned(),
            new_name: "order_id".to_owned(),
            new_json_name: "orderId".to_owned(),
        },
        BreakingChangeKind::FieldOneofChanged {
            old: OneofMembership::Outside,
            new: OneofMembership::Member("payment".to_owned()),
        },
        BreakingChangeKind::EnumDeleted,
        BreakingChangeKind::EnumValueDeleted { number: 1 },
        BreakingChangeKind::EnumValueChanged {
            number: 1,
            old_name: "STATE_OPEN".to_owned(),
            new_name: "STATE_ACTIVE".to_owned(),
        },
        BreakingChangeKind::RpcTypesChanged {
            old_request: "acme.orders.v1.CreateRequest".to_owned(),
            old_response: "acme.orders.v1.CreateResponse".to_owned(),
            new_request: "acme.orders.v1.NewRequest".to_owned(),
            new_response: "acme.orders.v1.CreateResponse".to_owned(),
        },
        BreakingChangeKind::ExchangePatternChanged {
            old: ExchangePattern::RequestResponse,
            new: ExchangePattern::RequestStream,
        },
        BreakingChangeKind::DispatchChanged {
            old: Dispatch::Unicast,
            new: Dispatch::Broadcast,
        },
        BreakingChangeKind::RpcDeleted,
    ]
}

#[test]
fn every_kind_reports_its_own_rule() {
    let rules: Vec<BreakingRule> = every_kind().iter().map(BreakingChangeKind::rule).collect();

    assert_eq!(rules, BreakingRule::ALL.to_vec());
}

#[test]
fn every_kind_explains_the_change() {
    let messages: Vec<String> = every_kind().iter().map(ToString::to_string).collect();

    assert_eq!(
        messages,
        vec![
            "the message was deleted",
            "field 2 was deleted without reserving both its number and its name",
            "field number 3 was reserved and is used again",
            "the field type changed from int32 to string",
            "the field cardinality changed from singular to repeated",
            "the field was renamed from `id` (JSON `id`) to `order_id` (JSON `orderId`)",
            "the field moved from no oneof to oneof `payment`",
            "the enum was deleted",
            "value 1 was deleted without reserving both its number and its name",
            "value 1 was renamed from `STATE_OPEN` to `STATE_ACTIVE`",
            "the request and response types changed from (acme.orders.v1.CreateRequest, \
             acme.orders.v1.CreateResponse) to (acme.orders.v1.NewRequest, \
             acme.orders.v1.CreateResponse)",
            "the exchange pattern changed from REQUEST_RESPONSE to REQUEST_STREAM",
            "the dispatch changed from UNICAST to BROADCAST",
            "the op was removed while it has live registrations or non-terminal calls",
        ]
    );
}

#[test]
fn change_reports_the_rule_of_its_kind() {
    let change = BreakingChange {
        path: path("acme.orders.v1.Order.id"),
        kind: BreakingChangeKind::FieldDeleted { number: 1 },
    };

    assert_eq!(change.rule(), BreakingRule::FieldDeleted);
}

#[test]
fn change_displays_rule_path_and_explanation() {
    let change = BreakingChange {
        path: path("acme.orders.v1.Order"),
        kind: BreakingChangeKind::MessageDeleted,
    };

    assert_eq!(
        change.to_string(),
        "MESSAGE_DELETED at acme.orders.v1.Order: the message was deleted"
    );
}

#[test]
fn breaking_changes_are_never_empty() {
    assert_eq!(BreakingChanges::new(Vec::new()), None);
}

#[test]
fn breaking_changes_keep_every_change_in_order_and_display_them_all() {
    let first = BreakingChange {
        path: path("acme.orders.v1.Order"),
        kind: BreakingChangeKind::MessageDeleted,
    };
    let second = BreakingChange {
        path: path("acme.orders.v1.State"),
        kind: BreakingChangeKind::EnumDeleted,
    };

    let changes = BreakingChanges::new(vec![first.clone(), second.clone()]).unwrap();

    assert_eq!(
        (changes.as_slice(), changes.to_string()),
        (
            [first, second].as_slice(),
            "breaking changes: MESSAGE_DELETED at acme.orders.v1.Order: the message was deleted; \
             ENUM_DELETED at acme.orders.v1.State: the enum was deleted"
                .to_owned()
        )
    );
}
