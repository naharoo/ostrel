use std::collections::HashMap;

use proptest::prelude::*;
use prost::Message as _;
use prost_reflect::{DynamicMessage, Kind, MapKey, ReflectMessage as _, Value};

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

#[test]
fn every_kind_of_field_is_written_as_protobuf_writes_it() {
    let mut part = keyed_message("Scalars");
    let part_type = part
        .descriptor()
        .get_field_by_name("part")
        .and_then(|field| field.kind().as_message().cloned())
        .expect("Scalars has a part");
    let mut named = DynamicMessage::new(part_type);
    named.set_field_by_name("name", Value::String("p".to_owned()));
    part.set_field_by_name("d", Value::F64(1.5));
    part.set_field_by_name("f", Value::F32(-2.5));
    part.set_field_by_name("i32", Value::I32(-7));
    part.set_field_by_name("i64", Value::I64(-8));
    part.set_field_by_name("u32", Value::U32(9));
    part.set_field_by_name("u64", Value::U64(10));
    part.set_field_by_name("s32", Value::I32(-11));
    part.set_field_by_name("s64", Value::I64(-12));
    part.set_field_by_name("x32", Value::U32(13));
    part.set_field_by_name("x64", Value::U64(14));
    part.set_field_by_name("sx32", Value::I32(-15));
    part.set_field_by_name("sx64", Value::I64(-16));
    part.set_field_by_name("flag", Value::Bool(true));
    part.set_field_by_name("raw", Value::Bytes(vec![1, 2, 3].into()));
    part.set_field_by_name("level", Value::EnumNumber(1));
    part.set_field_by_name("signed", Value::List(vec![Value::I32(-1), Value::I32(2)]));
    part.set_field_by_name(
        "names",
        Value::List(vec![
            Value::String("a".to_owned()),
            Value::String("b".to_owned()),
        ]),
    );
    part.set_field_by_name(
        "parts",
        Value::List(vec![
            Value::Message(named.clone()),
            Value::Message(named.clone()),
        ]),
    );
    part.set_field_by_name("part", Value::Message(named));
    part.set_field_by_name(
        "doubles",
        Value::List(vec![Value::F64(0.5), Value::F64(1.0)]),
    );

    assert_eq!(canonical_encoding(&part), part.encode_to_vec());
}

#[test]
fn a_list_or_a_map_has_no_payload_of_its_own() {
    let mut bytes = Vec::new();

    encode_payload(&Kind::Int32, &Value::List(vec![Value::I32(1)]), &mut bytes);
    encode_payload(&Kind::Int32, &Value::Map(HashMap::new()), &mut bytes);

    assert_eq!(bytes, Vec::<u8>::new());
}

fn decoded(name: &str, wire: &[u8]) -> DynamicMessage {
    DynamicMessage::decode(keyed_message(name).descriptor(), wire).expect("the wire bytes decode")
}

#[test]
fn wire_bytes_that_send_a_default_without_presence_hash_like_the_request_that_leaves_it_out() {
    let empty = request_hash(&keyed_message("Tagged"));
    let explicit_tag = decoded("Tagged", &[0x0a, 0x00]);
    let explicit_empty_packed_list = decoded("Tagged", &[0x1a, 0x00]);
    let explicit_unpacked_zero = decoded("Tagged", &[0x18, 0x00]);

    assert_eq!(request_hash(&explicit_tag), empty);
    assert_eq!(request_hash(&explicit_empty_packed_list), empty);
    assert_eq!(
        request_hash(&explicit_unpacked_zero),
        request_hash(&decoded("Tagged", &[0x1a, 0x01, 0x00]))
    );
    assert_eq!(canonical_encoding(&explicit_tag), Vec::<u8>::new());
}

#[test]
fn every_scalar_kind_sent_as_its_default_hashes_like_the_request_that_leaves_it_out() {
    let empty = request_hash(&keyed_message("Scalars"));
    let defaults: &[(&str, &[u8])] = &[
        ("double", &[0x09, 0, 0, 0, 0, 0, 0, 0, 0]),
        ("float", &[0x15, 0, 0, 0, 0]),
        ("int32", &[0x18, 0x00]),
        ("bool", &[0x68, 0x00]),
        ("bytes", &[0x72, 0x00]),
        ("enum", &[0x78, 0x00]),
    ];

    for (kind, wire) in defaults {
        assert_eq!(
            request_hash(&decoded("Scalars", wire)),
            empty,
            "{kind} sent as its default"
        );
    }
}

#[test]
fn a_field_with_presence_sent_as_its_default_is_not_the_request_that_leaves_it_out() {
    let absent = request_hash(&keyed_message("Ticketed"));
    let explicit_zero = decoded("Ticketed", &[0x08, 0x00]);

    assert_ne!(request_hash(&explicit_zero), absent);
    assert_eq!(canonical_encoding(&explicit_zero), vec![0x08, 0x00]);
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
