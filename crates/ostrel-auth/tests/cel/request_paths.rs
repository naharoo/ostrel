use ostrel_auth::cel::{CelEnvironment, CompileError};

use crate::support::{compiler, place_order_schema};

fn compile(source: &str) -> Result<(), CompileError> {
    compiler()
        .compile_config_expression::<bool>(CelEnvironment::AuthzCall(place_order_schema()), source)
        .map(drop)
}

fn unknown_field(path: &str, field: &str) -> Result<(), CompileError> {
    Err(CompileError::UnknownField {
        path: path.to_owned(),
        field: field.to_owned(),
    })
}

fn invalid_selection(path: &str, field: &str, operand: &str) -> Result<(), CompileError> {
    Err(CompileError::InvalidSelection {
        path: path.to_owned(),
        field: field.to_owned(),
        operand: operand.to_owned(),
    })
}

#[test]
fn scalar_fields_resolve() {
    for source in [
        "request.customer_id == 'c'",
        "request.quantity > 1",
        "request.express",
        "request.signature == b'x'",
        "request.discount > 0.5",
        "request.batch > 1u",
        "request.coupon == 'x'",
        "request.card_token == 'x' || request.invoice_ref == 'y'",
    ] {
        assert_eq!(compile(source), Ok(()), "{source}");
    }
}

#[test]
fn nested_message_fields_resolve() {
    assert_eq!(compile("request.shipping.city == 'Yerevan'"), Ok(()));
}

#[test]
fn recursive_message_fields_resolve() {
    assert_eq!(
        compile("request.category.parent.parent.name == 'root'"),
        Ok(())
    );
}

#[test]
fn enum_fields_resolve_as_int() {
    assert_eq!(compile("request.priority == 1"), Ok(()));
}

#[test]
fn timestamp_and_duration_fields_resolve_as_their_cel_types() {
    assert_eq!(
        compile("request.requested_at < now && request.hold_for > duration('1s')"),
        Ok(())
    );
}

#[test]
fn repeated_fields_resolve_by_index() {
    assert_eq!(
        compile("request.items[0].sku == 'a' && request.notes[1] == 'n'"),
        Ok(())
    );
}

#[test]
fn repeated_fields_resolve_in_comprehensions() {
    assert_eq!(
        compile("request.items.all(i, i.count > 0) && request.notes.exists(n, n == 'x')"),
        Ok(())
    );
}

#[test]
fn repeated_fields_support_size_and_in() {
    assert_eq!(
        compile("size(request.items) > 0 && 'x' in request.notes"),
        Ok(())
    );
}

#[test]
fn map_fields_resolve_by_index_and_selection() {
    assert_eq!(
        compile("request.tags['k'] == 'v' && request.tags.k == 'v'"),
        Ok(())
    );
}

#[test]
fn map_fields_with_int_keys_resolve_by_index() {
    assert_eq!(compile("request.items_by_position[1].sku == 'a'"), Ok(()));
}

#[test]
fn map_field_comprehension_iterates_keys() {
    assert_eq!(compile("request.tags.exists(k, k.startsWith('a'))"), Ok(()));
}

#[test]
fn presence_tests_resolve() {
    assert_eq!(
        compile("has(request.shipping) && has(request.shipping.city) && has(request.coupon)"),
        Ok(())
    );
}

#[test]
fn unknown_top_level_field_is_rejected() {
    assert_eq!(
        compile("request.customer == 'c'"),
        unknown_field("request", "customer")
    );
}

#[test]
fn unknown_nested_field_is_rejected() {
    assert_eq!(
        compile("request.shipping.street == 'x'"),
        unknown_field("request.shipping", "street")
    );
}

#[test]
fn unknown_field_in_presence_test_is_rejected() {
    assert_eq!(
        compile("has(request.shipping.street)"),
        unknown_field("request.shipping", "street")
    );
}

#[test]
fn unknown_field_of_repeated_element_is_rejected() {
    assert_eq!(
        compile("request.items[0].price > 1"),
        unknown_field("request.items[]", "price")
    );
}

#[test]
fn unknown_field_of_map_value_is_rejected() {
    assert_eq!(
        compile("request.items_by_position[1].price > 1"),
        unknown_field("request.items_by_position[]", "price")
    );
}

#[test]
fn unknown_field_of_comprehension_element_is_rejected() {
    assert_eq!(
        compile("request.items.all(i, i.price > 0)"),
        unknown_field("i", "price")
    );
}

#[test]
fn selecting_into_a_scalar_is_rejected() {
    assert_eq!(
        compile("request.customer_id.value == 'c'"),
        invalid_selection("request.customer_id", "value", "string")
    );
}

#[test]
fn selecting_into_a_repeated_field_is_rejected() {
    assert_eq!(
        compile("request.items.sku == 'a'"),
        invalid_selection("request.items", "sku", "list")
    );
}

#[test]
fn selecting_into_a_map_with_non_string_keys_is_rejected() {
    assert_eq!(
        compile("request.items_by_position.first == 'a'"),
        invalid_selection("request.items_by_position", "first", "map")
    );
}

#[test]
fn selecting_into_a_timestamp_is_rejected() {
    assert_eq!(
        compile("request.requested_at.seconds > 0"),
        invalid_selection("request.requested_at", "seconds", "timestamp")
    );
}

#[test]
fn indexing_a_message_is_rejected() {
    assert_eq!(
        compile("request.shipping['city'] == 'x'"),
        Err(CompileError::InvalidIndex {
            path: "request.shipping".to_owned(),
            operand: "acme.orders.v1.Address".to_owned()
        })
    );
}

#[test]
fn indexing_a_scalar_is_rejected() {
    assert_eq!(
        compile("request.customer_id[0] == 'c'"),
        Err(CompileError::InvalidIndex {
            path: "request.customer_id".to_owned(),
            operand: "string".to_owned()
        })
    );
}

#[test]
fn indexing_a_list_with_a_string_is_rejected() {
    assert_eq!(
        compile("request.items['a'].sku == 'a'"),
        Err(CompileError::InvalidIndex {
            path: "request.items".to_owned(),
            operand: "list".to_owned()
        })
    );
}

#[test]
fn iterating_a_scalar_is_rejected() {
    assert_eq!(
        compile("request.quantity.all(x, x > 0)"),
        Err(CompileError::NotIterable {
            path: "request.quantity".to_owned(),
            operand: "int".to_owned()
        })
    );
}

#[test]
fn iterating_a_message_is_rejected() {
    assert_eq!(
        compile("request.shipping.exists(x, x == 'city')"),
        Err(CompileError::NotIterable {
            path: "request.shipping".to_owned(),
            operand: "acme.orders.v1.Address".to_owned()
        })
    );
}
