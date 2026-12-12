use ostrel_config::ByteSize;
use ostrel_registry::schema_validation::{PayloadError, PayloadSchema};
use prost_reflect::{DynamicMessage, Value};

use super::*;
use crate::test_support::{ORDERS_CONTRACT, orders_revision};

const CREATE_ORDER: &str = "acme.orders.v1.CreateOrder";

fn create_order_schema() -> PayloadSchema {
    let revision = orders_revision(ORDERS_CONTRACT, 1);
    let pool = prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref()).unwrap();
    let message = pool
        .get_message_by_name("acme.orders.v1.CreateOrder")
        .unwrap();
    PayloadSchema::new(message).unwrap()
}

fn create_order(schema: &PayloadSchema, sku: &str) -> DynamicMessage {
    let mut message = DynamicMessage::new(schema.message().clone());
    message.set_field_by_name("sku", Value::String(sku.to_owned()));
    message.set_field_by_name("quantity", Value::U32(2));
    message
}

fn encoded(message: &DynamicMessage) -> Vec<u8> {
    prost::Message::encode_to_vec(message)
}

#[test]
fn a_valid_payload_decodes_into_the_request() {
    let schema = create_order_schema();
    let request = create_order(&schema, "A-1");

    assert_eq!(
        validate_request(
            &schema,
            None,
            Some(&encoded(&request)),
            ByteSize::from_kib(1)
        ),
        Ok(request)
    );
}

#[test]
fn a_request_naming_the_op_request_type_is_accepted() {
    let schema = create_order_schema();
    let request = create_order(&schema, "A-1");

    assert_eq!(
        validate_request(
            &schema,
            Some(CREATE_ORDER),
            Some(&encoded(&request)),
            ByteSize::from_kib(1)
        ),
        Ok(request)
    );
}

#[test]
fn a_call_without_a_payload_is_rejected() {
    let schema = create_order_schema();

    assert_eq!(
        validate_request(&schema, None, None, ByteSize::from_kib(1)),
        Err(Rejection::PayloadMissing)
    );
}

#[test]
fn an_empty_payload_is_the_default_request() {
    let schema = create_order_schema();

    assert_eq!(
        validate_request(&schema, None, Some(&[]), ByteSize::from_kib(1)),
        Ok(DynamicMessage::new(schema.message().clone()))
    );
}

#[test]
fn a_request_naming_another_type_is_rejected_before_it_is_decoded() {
    let schema = create_order_schema();

    assert_eq!(
        validate_request(
            &schema,
            Some("acme.orders.v1.Order"),
            Some(&[0xff]),
            ByteSize::from_kib(1)
        ),
        Err(Rejection::Payload(PayloadError::MessageTypeMismatch {
            expected: CREATE_ORDER.to_owned(),
            found: "acme.orders.v1.Order".to_owned(),
        }))
    );
}

#[test]
fn a_payload_at_the_size_limit_is_accepted_and_one_byte_more_is_too_large() {
    let schema = create_order_schema();
    let payload = encoded(&create_order(&schema, "A-1"));
    let limit = ByteSize::from_bytes(u64::try_from(payload.len()).unwrap());
    let smaller = ByteSize::from_bytes(limit.bytes() - 1);

    assert_eq!(
        (
            validate_request(&schema, None, Some(&payload), limit),
            validate_request(&schema, None, Some(&payload), smaller),
        ),
        (
            Ok(create_order(&schema, "A-1")),
            Err(Rejection::Payload(PayloadError::TooLarge {
                size: limit.bytes(),
                limit: smaller,
            }))
        )
    );
}

#[test]
fn a_payload_that_does_not_decode_is_rejected_with_the_decode_error() {
    let schema = create_order_schema();
    let garbage = [0x0a, 0x05, 0x41];
    let reason = schema
        .validate(&garbage, ByteSize::from_kib(1))
        .unwrap_err();

    assert_eq!(
        validate_request(&schema, None, Some(&garbage), ByteSize::from_kib(1)),
        Err(Rejection::Payload(reason))
    );
}

#[test]
fn a_first_item_a_header_leaves_out_is_an_empty_message_of_the_item_type() {
    let schema = create_order_schema();

    for checks in [ItemChecks::Decodes, ItemChecks::Validated] {
        let item = validate_first_item(&schema, None, None, ByteSize::from_kib(1), checks);

        assert_eq!(
            item,
            Ok(DynamicMessage::new(schema.message().clone())),
            "{checks:?}"
        );
    }
}

#[test]
fn the_type_a_caller_names_is_checked_for_a_first_item_a_header_leaves_out() {
    let schema = create_order_schema();

    let item = validate_first_item(
        &schema,
        Some("acme.orders.v1.Order"),
        None,
        ByteSize::from_kib(1),
        ItemChecks::Decodes,
    );

    assert_eq!(
        item,
        Err(Rejection::Payload(PayloadError::MessageTypeMismatch {
            expected: CREATE_ORDER.to_owned(),
            found: "acme.orders.v1.Order".to_owned(),
        }))
    );
}

#[test]
fn a_first_item_is_decoded_at_its_limit_and_refused_one_byte_over_it_whatever_is_checked() {
    let schema = create_order_schema();
    let item = encoded(&create_order(&schema, "A-1"));
    let size = u64::try_from(item.len()).unwrap();

    for checks in [ItemChecks::Decodes, ItemChecks::Validated] {
        assert_eq!(
            validate_first_item(
                &schema,
                None,
                Some(&item),
                ByteSize::from_bytes(size),
                checks
            ),
            Ok(create_order(&schema, "A-1")),
            "{checks:?} at the limit"
        );
        assert_eq!(
            validate_first_item(
                &schema,
                None,
                Some(&item),
                ByteSize::from_bytes(size - 1),
                checks
            ),
            Err(Rejection::Payload(PayloadError::TooLarge {
                size,
                limit: ByteSize::from_bytes(size - 1),
            })),
            "{checks:?} one byte over"
        );
    }
}

#[test]
fn a_first_item_that_does_not_decode_is_refused_whatever_is_checked() {
    let schema = create_order_schema();

    for checks in [ItemChecks::Decodes, ItemChecks::Validated] {
        let item = validate_first_item(
            &schema,
            None,
            Some(&[0xff, 0xff, 0xff]),
            ByteSize::from_kib(1),
            checks,
        );

        assert!(
            matches!(item, Err(Rejection::Payload(PayloadError::Undecodable(_)))),
            "{checks:?}: {item:?}"
        );
    }
}
