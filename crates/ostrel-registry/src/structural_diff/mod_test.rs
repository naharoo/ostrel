use super::*;
use crate::contract_descriptor::test_support::{orders_pool, package};

const BASE: &str = r#"
message CreateOrder { string sku = 1; uint32 quantity = 2; }
message Order { string id = 1; }
enum Status { STATUS_UNSPECIFIED = 0; STATUS_OPEN = 1; }
service Orders {
  rpc Create(CreateOrder) returns (Order);
  rpc Watch(CreateOrder) returns (stream Order);
}
"#;

type Shown = (ElementKind, String, ChangeKind);

fn diff(old: &str, new: &str) -> StructuralDiff {
    structural_diff(&orders_pool(old), &orders_pool(new), &package())
}

fn shown(old: &str, new: &str) -> Vec<Shown> {
    diff(old, new)
        .changes()
        .iter()
        .map(|change| (change.element, change.name.clone(), change.change))
        .collect()
}

fn entry(element: ElementKind, name: &str, change: ChangeKind) -> Shown {
    (element, name.to_owned(), change)
}

#[test]
fn identical_revisions_have_an_empty_diff() {
    let result = diff(BASE, BASE);

    assert!(result.is_empty());
    assert_eq!(result.changes(), &[]);
}

#[test]
fn a_message_added_shows_once_without_its_fields() {
    let new = format!("{BASE}\nmessage Receipt {{ string id = 1; string note = 2; }}\n");

    assert_eq!(
        shown(BASE, &new),
        vec![entry(
            ElementKind::Message,
            "acme.orders.v1.Receipt",
            ChangeKind::Added
        )]
    );
}

#[test]
fn a_message_removed_shows_once_without_its_fields() {
    let old = format!("{BASE}\nmessage Receipt {{ string id = 1; string note = 2; }}\n");

    assert_eq!(
        shown(&old, BASE),
        vec![entry(
            ElementKind::Message,
            "acme.orders.v1.Receipt",
            ChangeKind::Removed
        )]
    );
}

#[test]
fn a_field_added_or_removed_is_named_by_its_message_and_its_name() {
    let added = BASE.replace("string id = 1;", "string id = 1; string note = 2;");

    assert_eq!(
        shown(BASE, &added),
        vec![entry(
            ElementKind::Field,
            "acme.orders.v1.Order.note",
            ChangeKind::Added
        )]
    );
    assert_eq!(
        shown(&added, BASE),
        vec![entry(
            ElementKind::Field,
            "acme.orders.v1.Order.note",
            ChangeKind::Removed
        )]
    );
}

#[test]
fn a_field_whose_type_cardinality_or_name_changed_says_what_changed() {
    let retyped = BASE.replace("uint32 quantity = 2;", "uint64 quantity = 2;");
    let repeated = BASE.replace("uint32 quantity = 2;", "repeated uint32 quantity = 2;");
    let renamed = BASE.replace("uint32 quantity = 2;", "uint32 amount = 2;");

    let details = |new: &str| -> Vec<Option<String>> {
        diff(BASE, new)
            .changes()
            .iter()
            .map(|change| change.detail.clone())
            .collect()
    };

    assert_eq!(
        shown(BASE, &retyped),
        vec![entry(
            ElementKind::Field,
            "acme.orders.v1.CreateOrder.quantity",
            ChangeKind::Changed
        )]
    );
    assert_eq!(
        details(&retyped),
        vec![Some("the type changed from uint32 to uint64".to_owned())]
    );
    assert_eq!(
        details(&repeated),
        vec![Some(
            "the cardinality changed from optional to repeated".to_owned()
        )]
    );
    assert_eq!(
        details(&renamed),
        vec![Some(
            "the field number 2 was renamed from `quantity` to `amount`".to_owned()
        )]
    );
    assert_eq!(
        shown(BASE, &renamed),
        vec![entry(
            ElementKind::Field,
            "acme.orders.v1.CreateOrder.amount",
            ChangeKind::Changed
        )]
    );
}

#[test]
fn an_enum_and_its_values_are_added_removed_and_renamed_each_under_its_own_name() {
    let with_enum = format!("{BASE}\nenum Kind {{ KIND_UNSPECIFIED = 0; KIND_RUSH = 1; }}\n");
    let value_added = BASE.replace("STATUS_OPEN = 1;", "STATUS_OPEN = 1; STATUS_CLOSED = 2;");
    let value_renamed = BASE.replace("STATUS_OPEN = 1;", "STATUS_ACTIVE = 1;");

    assert_eq!(
        shown(BASE, &with_enum),
        vec![entry(
            ElementKind::Enum,
            "acme.orders.v1.Kind",
            ChangeKind::Added
        )]
    );
    assert_eq!(
        shown(&with_enum, BASE),
        vec![entry(
            ElementKind::Enum,
            "acme.orders.v1.Kind",
            ChangeKind::Removed
        )]
    );
    assert_eq!(
        shown(BASE, &value_added),
        vec![entry(
            ElementKind::EnumValue,
            "acme.orders.v1.Status.STATUS_CLOSED",
            ChangeKind::Added
        )]
    );
    assert_eq!(
        shown(&value_added, BASE),
        vec![entry(
            ElementKind::EnumValue,
            "acme.orders.v1.Status.STATUS_CLOSED",
            ChangeKind::Removed
        )]
    );
    assert_eq!(
        shown(BASE, &value_renamed),
        vec![entry(
            ElementKind::EnumValue,
            "acme.orders.v1.Status.STATUS_ACTIVE",
            ChangeKind::Changed
        )]
    );
    assert_eq!(
        diff(BASE, &value_renamed).changes()[0].detail.as_deref(),
        Some("the value number 1 was renamed from `STATUS_OPEN` to `STATUS_ACTIVE`")
    );
}

#[test]
fn a_service_added_or_removed_shows_once_without_its_ops() {
    let with_service =
        format!("{BASE}\nservice Refunds {{ rpc Issue(CreateOrder) returns (Order); }}\n");

    assert_eq!(
        shown(BASE, &with_service),
        vec![entry(
            ElementKind::Service,
            "acme.orders.v1.Refunds",
            ChangeKind::Added
        )]
    );
    assert_eq!(
        shown(&with_service, BASE),
        vec![entry(
            ElementKind::Service,
            "acme.orders.v1.Refunds",
            ChangeKind::Removed
        )]
    );
}

#[test]
fn an_op_added_removed_or_changed_is_named_by_its_op_id() {
    let added = BASE.replace(
        "rpc Watch",
        "rpc Cancel(Order) returns (Order);\n  rpc Watch",
    );
    let retyped = BASE.replace(
        "rpc Create(CreateOrder) returns (Order);",
        "rpc Create(CreateOrder) returns (CreateOrder);",
    );
    let streamed = BASE.replace(
        "rpc Create(CreateOrder) returns (Order);",
        "rpc Create(CreateOrder) returns (stream Order);",
    );

    assert_eq!(
        shown(BASE, &added),
        vec![entry(
            ElementKind::Op,
            "acme.orders.v1.Orders/Cancel",
            ChangeKind::Added
        )]
    );
    assert_eq!(
        shown(&added, BASE),
        vec![entry(
            ElementKind::Op,
            "acme.orders.v1.Orders/Cancel",
            ChangeKind::Removed
        )]
    );
    assert_eq!(
        shown(BASE, &retyped),
        vec![entry(
            ElementKind::Op,
            "acme.orders.v1.Orders/Create",
            ChangeKind::Changed
        )]
    );
    assert_eq!(
        diff(BASE, &retyped).changes()[0].detail.as_deref(),
        Some(
            "the types changed from (acme.orders.v1.CreateOrder, acme.orders.v1.Order) to (acme.orders.v1.CreateOrder, acme.orders.v1.CreateOrder)"
        )
    );
    assert_eq!(
        diff(BASE, &streamed).changes()[0].detail.as_deref(),
        Some("the streaming changed from unary to server streaming")
    );
}

#[test]
fn the_options_of_an_op_are_added_changed_and_removed() {
    let timed = |timeout: &str| {
        BASE.replace(
            "rpc Create(CreateOrder) returns (Order);",
            &format!(
                "rpc Create(CreateOrder) returns (Order) {{ option (ostrel.op) = {{ timeout: \"{timeout}\" }}; }}"
            ),
        )
    };
    let name = "acme.orders.v1.Orders/Create";

    assert_eq!(
        shown(BASE, &timed("5s")),
        vec![entry(ElementKind::Option, name, ChangeKind::Added)]
    );
    assert_eq!(
        shown(&timed("5s"), BASE),
        vec![entry(ElementKind::Option, name, ChangeKind::Removed)]
    );
    assert_eq!(
        shown(&timed("5s"), &timed("6s")),
        vec![entry(ElementKind::Option, name, ChangeKind::Changed)]
    );
    assert_eq!(shown(&timed("5s"), &timed("5s")), Vec::<Shown>::new());
}

#[test]
fn the_options_of_a_service_are_a_change_of_the_service_not_of_its_ops() {
    let defaulted = BASE.replace(
        "service Orders {",
        "service Orders {\n  option (ostrel.service_defaults) = { timeout: \"5s\" };",
    );

    assert_eq!(
        shown(BASE, &defaulted),
        vec![entry(
            ElementKind::Option,
            "acme.orders.v1.Orders",
            ChangeKind::Added
        )]
    );
}

#[test]
fn the_changes_come_in_a_stable_order_whatever_the_order_of_the_declarations() {
    let new = format!(
        "{BASE}\nmessage Zed {{ string a = 1; }}\nmessage Alpha {{ string a = 1; }}\nenum Kind {{ KIND_UNSPECIFIED = 0; }}\n"
    )
    .replace("string id = 1;", "string id = 1; string note = 2;");

    let first = shown(BASE, &new);
    let again = shown(BASE, &new);

    assert_eq!(first, again);
    assert_eq!(
        first,
        vec![
            entry(
                ElementKind::Message,
                "acme.orders.v1.Alpha",
                ChangeKind::Added
            ),
            entry(
                ElementKind::Message,
                "acme.orders.v1.Zed",
                ChangeKind::Added
            ),
            entry(
                ElementKind::Field,
                "acme.orders.v1.Order.note",
                ChangeKind::Added
            ),
            entry(ElementKind::Enum, "acme.orders.v1.Kind", ChangeKind::Added),
        ]
    );
}
