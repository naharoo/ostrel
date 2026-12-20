use ostrel_gateway_proto::ostrel::JsonUnknownFields;
use prost_reflect::{DynamicMessage, MessageDescriptor, ReflectMessage as _, Value};

use super::*;
use crate::test_support::keyed_message;

fn descriptor(name: &str) -> MessageDescriptor {
    keyed_message(name).descriptor()
}

fn decoded(name: &str, protobuf: &[u8]) -> DynamicMessage {
    DynamicMessage::decode(descriptor(name), protobuf).expect("the transcoded bytes decode")
}

fn nested(depth: usize) -> String {
    let mut json = String::new();
    for _ in 0..depth {
        json.push_str("{\"a\":");
    }
    json.push('1');
    for _ in 0..depth {
        json.push('}');
    }
    json
}

#[test]
fn a_field_is_read_by_its_json_name_and_by_its_proto_name() {
    let by_json_name = json_to_protobuf(
        &descriptor("Reservation"),
        br#"{"reservationId":"r-1","sku":"A-1"}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap();
    let by_proto_name = json_to_protobuf(
        &descriptor("Reservation"),
        br#"{"reservation_id":"r-1","sku":"A-1"}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap();

    assert_eq!(by_json_name, by_proto_name);
    let message = decoded("Reservation", &by_json_name);
    assert_eq!(
        message
            .get_field_by_name("reservation_id")
            .unwrap()
            .as_ref(),
        &Value::String("r-1".to_owned())
    );
}

#[test]
fn an_int64_is_read_from_a_string_and_a_number_and_an_enum_by_name_and_by_number() {
    let json = br#"{"i64":"9007199254740993","u64":7,"level":"ONE","flag":true,"raw":"AQID"}"#;
    let by_name =
        json_to_protobuf(&descriptor("Scalars"), json, JsonUnknownFields::Reject).unwrap();
    let by_number = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"i64":9007199254740993,"u64":"7","level":1,"flag":true,"raw":"AQID"}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap();

    assert_eq!(by_name, by_number);
    let message = decoded("Scalars", &by_name);
    assert_eq!(
        message.get_field_by_name("i64").unwrap().as_ref(),
        &Value::I64(9_007_199_254_740_993)
    );
    assert_eq!(
        message.get_field_by_name("raw").unwrap().as_ref(),
        &Value::Bytes(vec![1, 2, 3].into())
    );
}

#[test]
fn an_unknown_key_in_the_message_a_map_holds_is_listed_under_the_key_of_its_entry() {
    let error = json_to_protobuf(
        &descriptor("Atlas"),
        br#"{"regions":{"eu":{"name":"x","bogus":1}}}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap_err();

    assert_eq!(
        error,
        TranscodeError::UnknownFields(vec!["regions.eu.bogus".to_owned()])
    );
}

#[test]
fn an_escaped_quote_does_not_end_a_string_and_the_brackets_after_it_still_count() {
    let deep = "[".repeat(MAX_JSON_DEPTH);
    let json = format!(r#"{{"sku":"a\"b","more":{deep}1"#);

    assert_eq!(
        json_to_protobuf(
            &descriptor("Stamped"),
            json.as_bytes(),
            JsonUnknownFields::Reject
        )
        .unwrap_err(),
        TranscodeError::TooDeep {
            limit: MAX_JSON_DEPTH
        }
    );
}

#[test]
fn a_key_the_message_does_not_have_is_refused_and_every_such_key_is_listed_with_its_path() {
    let error = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"flag":true,"extra":1,"part":{"name":"n","colour":"red"},"parts":[{"name":"a"},{"size":2}],"names":["x"]}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap_err();

    assert_eq!(
        error,
        TranscodeError::UnknownFields(vec![
            "extra".to_owned(),
            "part.colour".to_owned(),
            "parts[1].size".to_owned(),
        ])
    );
}

fn any_descriptor() -> MessageDescriptor {
    prost_reflect::DescriptorPool::global()
        .get_message_by_name("google.protobuf.Any")
        .expect("the global pool holds the well-known types")
}

const ANY_WITH_A_STRANGER: &[u8] =
    br#"{"@type":"type.googleapis.com/google.protobuf.Duration","value":"1s","bogus":1}"#;

#[test]
fn an_enum_name_the_message_does_not_have_is_refused_naming_it_where_the_policy_rejects() {
    for policy in [JsonUnknownFields::Reject, JsonUnknownFields::Unspecified] {
        let error =
            json_to_protobuf(&descriptor("Scalars"), br#"{"level":"URGNET"}"#, policy).unwrap_err();

        assert!(
            matches!(&error, TranscodeError::Invalid(detail) if detail.contains("unrecognized enum value 'URGNET'")),
            "{policy:?} gave {error:?}"
        );
    }
}

#[test]
fn an_enum_name_the_message_does_not_have_leaves_the_field_at_its_default_where_the_policy_ignores_it()
 {
    let misspelt = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"level":"URGNET","flag":true}"#,
        JsonUnknownFields::Ignore,
    )
    .unwrap();
    let absent = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"flag":true}"#,
        JsonUnknownFields::Ignore,
    )
    .unwrap();

    assert_eq!(misspelt, absent);
}

#[test]
fn an_unknown_member_of_a_well_known_type_is_refused_where_the_policy_rejects() {
    let error = json_to_protobuf(
        &any_descriptor(),
        ANY_WITH_A_STRANGER,
        JsonUnknownFields::Reject,
    )
    .unwrap_err();

    assert!(
        matches!(&error, TranscodeError::Invalid(detail) if detail.contains("unrecognized field name 'bogus'")),
        "gave {error:?}"
    );
}

#[test]
fn an_unknown_member_of_a_well_known_type_is_dropped_where_the_policy_ignores_it() {
    let with = json_to_protobuf(
        &any_descriptor(),
        ANY_WITH_A_STRANGER,
        JsonUnknownFields::Ignore,
    )
    .unwrap();
    let without = json_to_protobuf(
        &any_descriptor(),
        br#"{"@type":"type.googleapis.com/google.protobuf.Duration","value":"1s"}"#,
        JsonUnknownFields::Ignore,
    )
    .unwrap();

    assert_eq!(with, without);
}

#[test]
fn the_keys_of_a_scalar_map_are_not_unknown_keys() {
    let error = json_to_protobuf(
        &descriptor("Tagged"),
        br#"{"tag":"t","labels":{"a":"b"},"mystery":1}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap_err();

    assert_eq!(
        error,
        TranscodeError::UnknownFields(vec!["mystery".to_owned()])
    );
}

#[test]
fn an_unknown_key_is_dropped_where_the_policy_ignores_it() {
    let with = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"flag":true,"extra":1,"part":{"name":"n","colour":"red"}}"#,
        JsonUnknownFields::Ignore,
    )
    .unwrap();
    let without = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"flag":true,"part":{"name":"n"}}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap();

    assert_eq!(with, without);
}

#[test]
fn a_policy_that_says_nothing_rejects_unknown_keys() {
    let error = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"extra":1}"#,
        JsonUnknownFields::Unspecified,
    )
    .unwrap_err();

    assert_eq!(
        error,
        TranscodeError::UnknownFields(vec!["extra".to_owned()])
    );
}

#[test]
fn json_at_the_depth_limit_is_read_and_one_level_deeper_is_refused() {
    let at_limit = nested(MAX_JSON_DEPTH);
    let past_limit = nested(MAX_JSON_DEPTH + 1);

    assert_eq!(
        json_to_protobuf(
            &descriptor("Stamped"),
            at_limit.as_bytes(),
            JsonUnknownFields::Reject
        )
        .unwrap_err(),
        TranscodeError::UnknownFields(vec!["a".to_owned()]),
        "the document passed the depth check and was judged by its keys"
    );
    assert_eq!(
        json_to_protobuf(
            &descriptor("Stamped"),
            past_limit.as_bytes(),
            JsonUnknownFields::Reject
        )
        .unwrap_err(),
        TranscodeError::TooDeep {
            limit: MAX_JSON_DEPTH
        }
    );
}

#[test]
fn a_body_of_nothing_but_opening_brackets_is_refused_for_its_depth() {
    let bomb = "[".repeat(1_000_000);

    assert_eq!(
        json_to_protobuf(
            &descriptor("Stamped"),
            bomb.as_bytes(),
            JsonUnknownFields::Ignore
        )
        .unwrap_err(),
        TranscodeError::TooDeep {
            limit: MAX_JSON_DEPTH
        }
    );
}

#[test]
fn an_escaped_backslash_before_a_closing_quote_ends_the_string_and_the_brackets_after_it_count() {
    let deep = "[".repeat(MAX_JSON_DEPTH);
    let json = format!(r#"{{"sku":"a\\","more":{deep}1"#);

    assert_eq!(
        json_to_protobuf(
            &descriptor("Stamped"),
            json.as_bytes(),
            JsonUnknownFields::Reject
        )
        .unwrap_err(),
        TranscodeError::TooDeep {
            limit: MAX_JSON_DEPTH
        }
    );
}

#[test]
fn brackets_inside_a_string_do_not_count_as_depth() {
    let brackets = "[".repeat(MAX_JSON_DEPTH * 2);
    let json = format!(r#"{{"sku":"{brackets}\"{brackets}"}}"#);

    let protobuf = json_to_protobuf(
        &descriptor("Stamped"),
        json.as_bytes(),
        JsonUnknownFields::Reject,
    )
    .unwrap();

    assert_eq!(
        decoded("Stamped", &protobuf)
            .get_field_by_name("sku")
            .unwrap()
            .as_ref(),
        &Value::String(format!("{brackets}\"{brackets}"))
    );
}

#[test]
fn a_body_that_is_not_json_or_not_an_object_or_has_a_wrong_type_is_invalid() {
    for body in [
        &b" "[..],
        b"not json",
        b"[1,2]",
        b"{\"sku\":1",
        b"{\"sku\":1}",
        b"{\"sku\":\"a\"} trailing",
    ] {
        let error =
            json_to_protobuf(&descriptor("Stamped"), body, JsonUnknownFields::Reject).unwrap_err();
        assert!(
            matches!(error, TranscodeError::Invalid(ref detail) if !detail.is_empty()),
            "{body:?} gave {error:?}"
        );
    }
}

#[test]
fn a_message_is_written_as_canonical_json_with_every_field_and_int64_as_a_string() {
    let json = json_to_protobuf(
        &descriptor("Scalars"),
        br#"{"i64":"5","level":"ONE","parts":[{"name":"a"}]}"#,
        JsonUnknownFields::Reject,
    )
    .unwrap();

    let written = protobuf_to_json(&descriptor("Scalars"), &json).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&written).unwrap();

    assert_eq!(written["i64"], serde_json::json!("5"));
    assert_eq!(written["u64"], serde_json::json!("0"));
    assert_eq!(written["level"], serde_json::json!("ONE"));
    assert_eq!(written["flag"], serde_json::json!(false));
    assert_eq!(written["parts"], serde_json::json!([{"name": "a"}]));
}

#[test]
fn bytes_that_are_not_the_message_do_not_become_json() {
    let error = protobuf_to_json(&descriptor("Stamped"), &[0xff, 0xff, 0xff]).unwrap_err();

    assert!(matches!(error, TranscodeError::Invalid(ref detail) if !detail.is_empty()));
}

#[test]
fn a_field_the_revision_does_not_know_is_left_out_of_the_json() {
    let mut newer = decoded("Stamped", &[]);
    newer.set_field_by_name("sku", Value::String("A".to_owned()));
    let mut bytes = newer.encode_to_vec();
    bytes.extend_from_slice(&[0x50, 0x07]);

    let written = protobuf_to_json(&descriptor("Stamped"), &bytes).unwrap();

    assert_eq!(written, br#"{"sku":"A"}"#);
}

#[test]
fn an_empty_body_is_the_empty_message_whatever_the_policy_for_unknown_keys() {
    for policy in [
        JsonUnknownFields::Reject,
        JsonUnknownFields::Ignore,
        JsonUnknownFields::Unspecified,
    ] {
        assert_eq!(
            json_to_protobuf(&descriptor("Stamped"), b"", policy),
            json_to_protobuf(&descriptor("Stamped"), b"{}", policy),
            "{policy:?}"
        );
        assert_eq!(
            json_to_protobuf(&descriptor("Stamped"), b"", policy),
            Ok(Vec::new()),
            "{policy:?}"
        );
    }
}

fn struct_descriptor() -> MessageDescriptor {
    prost_reflect::DescriptorPool::global()
        .get_message_by_name("google.protobuf.Struct")
        .expect("the global pool holds the well-known types")
}

#[test]
fn a_struct_nested_as_deep_as_the_decoder_reads_is_transcoded() {
    let json = nested(STRUCT_LEVELS_THE_DECODER_READS);

    let protobuf = json_to_protobuf(
        &struct_descriptor(),
        json.as_bytes(),
        JsonUnknownFields::Reject,
    )
    .expect("the Struct is read");

    assert!(DynamicMessage::decode(struct_descriptor(), protobuf.as_slice()).is_ok());
}

#[test]
fn a_struct_nested_past_what_the_decoder_reads_is_refused_for_its_depth_not_as_a_body_that_is_not_json()
 {
    for depth in [STRUCT_LEVELS_THE_DECODER_READS + 1, MAX_JSON_DEPTH] {
        let json = nested(depth);

        let error = json_to_protobuf(
            &struct_descriptor(),
            json.as_bytes(),
            JsonUnknownFields::Reject,
        )
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "the JSON nests deeper than the message can hold",
            "{depth} levels"
        );
    }
}

const STRUCT_LEVELS_THE_DECODER_READS: usize = 50;
