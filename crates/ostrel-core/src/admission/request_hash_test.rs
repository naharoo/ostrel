use proptest::prelude::*;
use prost::Message as _;
use prost_reflect::{DynamicMessage, MapKey, ReflectMessage as _, Value};

use super::*;
use crate::test_support::keyed_message;

fn tagged(tag: &str, labels: &[(&str, &str)]) -> DynamicMessage {
    let mut request = keyed_message("Tagged");
    request.set_field_by_name("tag", Value::String(tag.to_owned()));
    request.set_field_by_name(
        "labels",
        Value::Map(
            labels
                .iter()
                .map(|(key, value)| {
                    (
                        MapKey::String((*key).to_owned()),
                        Value::String((*value).to_owned()),
                    )
                })
                .collect(),
        ),
    );
    request
}

#[test]
fn the_hash_of_an_empty_request_is_the_sha256_of_no_bytes() {
    assert_eq!(
        request_hash(&keyed_message("Tagged")),
        [
            0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
            0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
            0x78, 0x52, 0xb8, 0x55,
        ]
    );
}

#[test]
fn fields_are_written_in_the_order_of_their_numbers_and_map_entries_in_the_order_of_their_keys() {
    let request = tagged("a", &[("b", "2"), ("a", "1")]);

    assert_eq!(
        canonical_encoding(&request),
        vec![
            0x0a, 0x01, b'a', // tag
            0x12, 0x06, 0x0a, 0x01, b'a', 0x12, 0x01, b'1', // labels["a"] = "1"
            0x12, 0x06, 0x0a, 0x01, b'b', 0x12, 0x01, b'2', // labels["b"] = "2"
        ]
    );
}

#[test]
fn a_repeated_scalar_field_is_packed() {
    let mut request = keyed_message("Tagged");
    request.set_field_by_name(
        "numbers",
        Value::List(vec![Value::U32(1), Value::U32(2), Value::U32(300)]),
    );

    assert_eq!(
        canonical_encoding(&request),
        vec![0x1a, 0x04, 0x01, 0x02, 0xac, 0x02]
    );
}

#[test]
fn a_field_that_holds_its_default_is_not_written() {
    let mut request = keyed_message("Tagged");
    request.set_field_by_name("tag", Value::String(String::new()));

    assert_eq!(canonical_encoding(&request), Vec::<u8>::new());
}

#[test]
fn unknown_fields_follow_the_known_ones_in_the_order_they_were_received() {
    let descriptor = keyed_message("Reservation").descriptor();
    let received = [
        0x98, 0x06, 0x05, // unknown field 99 = 5, before the known one on the wire
        0x0a, 0x01, b'r', // reservation_id = "r"
        0xa0, 0x06, 0x07, // unknown field 100 = 7
    ];
    let request = DynamicMessage::decode(descriptor, received.as_slice()).unwrap();

    assert_eq!(
        canonical_encoding(&request),
        vec![0x0a, 0x01, b'r', 0x98, 0x06, 0x05, 0xa0, 0x06, 0x07]
    );
}

#[test]
fn two_requests_of_the_same_content_hash_alike_however_their_map_was_built() {
    let one = tagged("a", &[("x", "1"), ("y", "2"), ("z", "3")]);
    let other = tagged("a", &[("z", "3"), ("x", "1"), ("y", "2")]);

    assert_eq!(request_hash(&one), request_hash(&other));
}

#[test]
fn a_request_that_differs_in_any_field_hashes_differently() {
    let base = tagged("a", &[("x", "1")]);

    for (what, other) in [
        ("tag", tagged("b", &[("x", "1")])),
        ("a label's value", tagged("a", &[("x", "2")])),
        ("a label's key", tagged("a", &[("y", "1")])),
        ("an extra label", tagged("a", &[("x", "1"), ("y", "1")])),
    ] {
        assert_ne!(request_hash(&base), request_hash(&other), "{what}");
    }
}

#[test]
fn the_hash_is_that_of_the_bytes_a_decoded_request_encodes_to_when_it_has_no_map() {
    let mut request = keyed_message("Reservation");
    request.set_field_by_name("reservation_id", Value::String("res-1".to_owned()));
    request.set_field_by_name("sku", Value::String("A-1".to_owned()));

    assert_eq!(canonical_encoding(&request), request.encode_to_vec());
}

proptest! {
    #[test]
    fn the_hash_of_a_request_does_not_depend_on_the_order_its_map_entries_arrive_in(
        entries in prop::collection::btree_map("[a-z]{1,6}", "[a-z0-9]{0,6}", 0..12),
        tag in "[a-z]{0,8}",
    ) {
        let forward = entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        let mut backward = forward.clone();
        backward.reverse();

        prop_assert_eq!(
            request_hash(&tagged(&tag, &forward)),
            request_hash(&tagged(&tag, &backward))
        );
        prop_assert_eq!(
            canonical_encoding(&tagged(&tag, &forward)),
            canonical_encoding(&tagged(&tag, &backward))
        );
    }

    #[test]
    fn a_request_decoded_from_the_canonical_bytes_hashes_as_the_request_did(
        entries in prop::collection::btree_map("[a-z]{1,6}", "[a-z0-9]{0,6}", 0..12),
        tag in "[a-z]{0,8}",
    ) {
        let pairs = entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        let request = tagged(&tag, &pairs);
        let decoded = DynamicMessage::decode(
            request.descriptor(),
            canonical_encoding(&request).as_slice(),
        )
        .expect("the canonical bytes decode");

        prop_assert_eq!(request_hash(&decoded), request_hash(&request));
    }
}
