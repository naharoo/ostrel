use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, InvokeServerFrame, invoke_server_frame};
use prost::Message as _;
use serde_json::{Value, json};

use crate::frames::{FrameError, Messages};

const SERVER_FRAME: &str = "ostrel.gateway.v1.InvokeServerFrame";

fn decoded(bytes: &[u8]) -> InvokeServerFrame {
    InvokeServerFrame::decode(bytes).expect("the bytes the runner writes are a frame")
}

fn encoded(frame: &Value) -> Result<InvokeServerFrame, FrameError> {
    Messages::gateway()
        .to_bytes(SERVER_FRAME, frame)
        .map(|bytes| decoded(&bytes))
}

fn refusal(frame: &Value) -> String {
    match encoded(frame) {
        Err(FrameError::RawForm { error, .. }) => error.to_string(),
        other => panic!("expected a raw form refusal, got {other:?}"),
    }
}

fn outcome_of(frame: InvokeServerFrame) -> ostrel_gateway_proto::ostrel::gateway::v1::Outcome {
    match frame.frame {
        Some(invoke_server_frame::Frame::Final(done)) => done.outcome.unwrap(),
        other => panic!("expected a final frame, got {other:?}"),
    }
}

#[test]
fn a_raw_enum_is_written_as_the_number_the_scenario_gave() {
    let frame = encoded(&json!({"final": {"outcome": {"code": {"$raw_enum": 99}}}})).unwrap();
    assert_eq!(outcome_of(frame).code, 99);
}

#[test]
fn a_number_just_past_the_last_name_is_written_as_it_is() {
    let frame = encoded(&json!({"final": {"outcome": {"code": {"$raw_enum": 17}}}})).unwrap();
    assert_eq!(outcome_of(frame).code, 17);
}

#[test]
fn a_negative_raw_enum_is_written_as_the_number_the_scenario_gave() {
    let frame = encoded(&json!({"final": {"outcome": {"executed": {"$raw_enum": -1}}}})).unwrap();
    assert_eq!(outcome_of(frame).executed, -1);
}

#[test]
fn a_raw_enum_beside_fields_that_are_named_leaves_them_as_written() {
    let frame = encoded(&json!({"final": {"outcome": {
        "code": "OK", "executed": {"$raw_enum": 40}, "detail": "d"
    }}}))
    .unwrap();
    let outcome = outcome_of(frame);
    assert_eq!(
        (outcome.code, outcome.executed, outcome.detail.as_str()),
        (1, 40, "d")
    );
    assert_ne!(Executed::Yes as i32, 40);
}

#[test]
fn an_unset_message_field_is_absent_where_an_empty_one_is_present() {
    let unset = encoded(&json!({"final": {"outcome": {"$unset": true}}})).unwrap();
    let Some(invoke_server_frame::Frame::Final(done)) = unset.frame else {
        panic!("expected a final frame");
    };
    assert_eq!(done.outcome, None);
    let empty = encoded(&json!({"final": {"outcome": {}}})).unwrap();
    let Some(invoke_server_frame::Frame::Final(done)) = empty.frame else {
        panic!("expected a final frame");
    };
    assert!(done.outcome.is_some());
}

#[test]
fn an_unset_member_of_a_oneof_leaves_the_oneof_unset() {
    let frame = encoded(&json!({"final": {"$unset": true}})).unwrap();
    assert_eq!(frame.frame, None);
}

#[test]
fn a_raw_enum_on_a_field_that_is_no_enum_is_refused_with_its_path() {
    assert_eq!(
        refusal(&json!({"final": {"outcome": {"detail": {"$raw_enum": 1}}}})),
        "`final.outcome.detail` is no enum field, so `$raw_enum` cannot be written on it"
    );
}

#[test]
fn a_raw_enum_on_a_message_field_is_refused() {
    assert_eq!(
        refusal(&json!({"final": {"outcome": {"$raw_enum": 1}}})),
        "`final.outcome` is no enum field, so `$raw_enum` cannot be written on it"
    );
}

#[test]
fn a_raw_enum_naming_a_value_the_proto_names_is_refused_with_the_name() {
    assert_eq!(
        refusal(&json!({"final": {"outcome": {"code": {"$raw_enum": 1}}}})),
        "`final.outcome.code` is `OK` for 1: write the name, `$raw_enum` is only for a number the enum does not name"
    );
}

#[test]
fn a_raw_enum_of_zero_is_refused_while_the_enum_names_zero() {
    assert_eq!(
        refusal(&json!({"final": {"outcome": {"code": {"$raw_enum": 0}}}})),
        "`final.outcome.code` is `OUTCOME_CODE_UNSPECIFIED` for 0: write the name, `$raw_enum` is only for a number the enum does not name"
    );
}

#[test]
fn a_raw_enum_that_is_no_whole_number_of_32_bits_is_refused() {
    for bad in [
        json!("99"),
        json!(1.5),
        json!(2_147_483_648_i64),
        json!(null),
        json!(true),
    ] {
        assert_eq!(
            refusal(&json!({"final": {"outcome": {"code": {"$raw_enum": bad}}}})),
            "`$raw_enum` on `final.outcome.code` takes one whole number of 32 bits and nothing beside it",
            "{bad}"
        );
    }
}

#[test]
fn a_raw_enum_with_another_key_beside_it_is_refused() {
    assert_eq!(
        refusal(&json!({"final": {"outcome": {"code": {"$raw_enum": 99, "x": 1}}}})),
        "`$raw_enum` on `final.outcome.code` takes one whole number of 32 bits and nothing beside it"
    );
}

#[test]
fn an_unset_that_is_not_true_is_refused() {
    for bad in [json!(false), json!(1), json!("true"), json!(null)] {
        assert_eq!(
            refusal(&json!({"final": {"outcome": {"$unset": bad}}})),
            "`$unset` on `final.outcome` takes `true` and nothing beside it",
            "{bad}"
        );
    }
}

#[test]
fn an_unset_with_another_key_beside_it_is_refused() {
    assert_eq!(
        refusal(&json!({"final": {"outcome": {"$unset": true, "detail": "d"}}})),
        "`$unset` on `final.outcome` takes `true` and nothing beside it"
    );
}

#[test]
fn a_raw_form_and_an_unset_in_one_object_are_refused() {
    assert_eq!(
        refusal(&json!({"final": {"outcome": {"code": {"$raw_enum": 99, "$unset": true}}}})),
        "`$raw_enum` on `final.outcome.code` takes one whole number of 32 bits and nothing beside it"
    );
}

#[test]
fn a_raw_form_inside_a_repeated_field_is_refused() {
    assert_eq!(
        refusal(&json!({"final": {"branches": [{"outcome": {"code": {"$raw_enum": 99}}}]}})),
        "`final.branches` is repeated or a map: `$raw_enum` and `$unset` are written on a singular field only"
    );
}

#[test]
fn an_unknown_field_beside_a_raw_form_is_still_refused_as_an_unknown_field() {
    let refused = encoded(&json!({"final": {"outcome": {"code": {"$raw_enum": 99}, "nope": 1}}}));
    assert!(
        matches!(refused, Err(FrameError::Unwritable { .. })),
        "{refused:?}"
    );
}

#[test]
fn a_raw_form_on_a_field_the_message_does_not_have_is_an_unknown_field() {
    let refused = encoded(&json!({"final": {"outcome": {"nope": {"$raw_enum": 99}}}}));
    assert!(
        matches!(refused, Err(FrameError::Unwritable { .. })),
        "{refused:?}"
    );
}

#[test]
fn the_forms_of_a_frame_are_checked_without_resolving_its_captures() {
    let messages = Messages::gateway();
    let frame =
        json!({"accepted": {"call_id": "$id"}, "final": {"outcome": {"code": {"$raw_enum": 99}}}});
    assert_eq!(messages.check_forms(SERVER_FRAME, &frame), Ok(()));
}

#[test]
fn a_refused_form_is_refused_when_the_forms_of_a_frame_are_checked() {
    let frame = json!({"final": {"outcome": {"code": {"$raw_enum": 1}, "call_id": "$id"}}});
    assert_eq!(
        Messages::gateway()
            .check_forms(SERVER_FRAME, &frame)
            .unwrap_err()
            .to_string(),
        "the frame is no `ostrel.gateway.v1.InvokeServerFrame`: `final.outcome.code` is `OK` for 1: write the name, `$raw_enum` is only for a number the enum does not name"
    );
}

#[test]
fn checking_the_forms_of_a_message_the_protocol_does_not_have_is_refused() {
    assert_eq!(
        Messages::gateway().check_forms("ostrel.gateway.v1.Nope", &json!({})),
        Err(FrameError::UnknownMessage(
            "ostrel.gateway.v1.Nope".to_owned()
        ))
    );
}

const CLIENT_FRAME: &str = "ostrel.gateway.v1.InvokeClientFrame";
const IDENTITY: &str = "ostrel.gateway.v1.Identity";
const HEARTBEAT_ACK: &str = "ostrel.gateway.v1.HeartbeatAck";

fn bytes_of(type_name: &str, frame: &Value) -> Vec<u8> {
    Messages::gateway()
        .to_bytes(type_name, frame)
        .expect("the frame is written")
}

fn loads(type_name: &str, frame: &Value) {
    assert_eq!(Messages::gateway().check_forms(type_name, frame), Ok(()));
}

/// The refusal a scenario meets when it loads is the one the runner would meet when it sends.
fn refused_at_load_and_at_send(type_name: &str, frame: &Value, reason: &str) {
    let expected = format!("the frame is no `{type_name}`: {reason}");
    let messages = Messages::gateway();
    assert_eq!(
        messages
            .check_forms(type_name, frame)
            .unwrap_err()
            .to_string(),
        expected,
        "at load"
    );
    assert_eq!(
        messages.to_bytes(type_name, frame).unwrap_err().to_string(),
        expected,
        "at send"
    );
}

#[test]
fn an_unnamed_positive_number_is_one_tag_and_one_varint_on_the_wire() {
    assert_eq!(
        bytes_of(
            SERVER_FRAME,
            &json!({"final": {"outcome": {"code": {"$raw_enum": 99}}}})
        ),
        [0x32, 0x04, 0x0a, 0x02, 0x08, 0x63]
    );
}

#[test]
fn the_largest_number_is_a_five_byte_varint_on_the_wire() {
    assert_eq!(
        bytes_of(
            SERVER_FRAME,
            &json!({"final": {"outcome": {"code": {"$raw_enum": 2_147_483_647}}}})
        ),
        [0x32, 0x08, 0x0a, 0x06, 0x08, 0xff, 0xff, 0xff, 0xff, 0x07]
    );
}

#[test]
fn minus_one_is_a_ten_byte_varint_on_the_wire() {
    assert_eq!(
        bytes_of(
            SERVER_FRAME,
            &json!({"final": {"outcome": {"executed": {"$raw_enum": -1}}}})
        ),
        [
            0x32, 0x0d, 0x0a, 0x0b, 0x10, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0x01
        ]
    );
}

#[test]
fn the_smallest_number_is_a_ten_byte_varint_on_the_wire() {
    assert_eq!(
        bytes_of(
            SERVER_FRAME,
            &json!({"final": {"outcome": {"code": {"$raw_enum": -2_147_483_648_i64}}}})
        ),
        [
            0x32, 0x0d, 0x0a, 0x0b, 0x08, 0x80, 0x80, 0x80, 0x80, 0xf8, 0xff, 0xff, 0xff, 0xff,
            0x01
        ]
    );
}

#[test]
fn a_raw_enum_inside_a_repeated_message_is_written_where_the_proto_has_it() {
    assert_eq!(
        bytes_of(
            SERVER_FRAME,
            &json!({"final": {"branches": [{"outcome": {"code": {"$raw_enum": 99}}}]}})
        ),
        [0x32, 0x06, 0x1a, 0x04, 0x12, 0x02, 0x08, 0x63]
    );
}

#[test]
fn a_raw_enum_in_the_attempts_of_a_heartbeat_ack_is_the_state_of_one_attempt() {
    assert_eq!(
        bytes_of(
            HEARTBEAT_ACK,
            &json!({"attempts": [{"state": {"$raw_enum": 9}}]})
        ),
        [0x12, 0x02, 0x10, 0x09]
    );
}

#[test]
fn a_raw_enum_naming_a_value_inside_a_repeated_message_is_refused_with_its_path() {
    refused_at_load_and_at_send(
        HEARTBEAT_ACK,
        &json!({"attempts": [{"state": {"$raw_enum": 3}}]}),
        "`attempts[0].state` is `GONE` for 3: write the name, `$raw_enum` is only for a number the enum does not name",
    );
}

#[test]
fn a_raw_enum_on_the_second_element_of_a_list_is_refused_at_that_element() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"branches": [{}, {"outcome": {"code": {"$raw_enum": 1}}}]}}),
        "`final.branches[1].outcome.code` is `OK` for 1: write the name, `$raw_enum` is only for a number the enum does not name",
    );
}

#[test]
fn a_raw_enum_on_a_whole_list_is_refused() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"branches": {"$raw_enum": 99}}}),
        "`final.branches` is repeated: `$raw_enum` is written on one element of it, not on the field",
    );
}

#[test]
fn a_raw_enum_on_a_value_of_a_map_that_is_no_enum_is_refused_at_that_value() {
    refused_at_load_and_at_send(
        IDENTITY,
        &json!({"labels": {"env": {"$raw_enum": 1}}}),
        "`labels[env]` is no enum field, so `$raw_enum` cannot be written on it",
    );
}

#[test]
fn a_form_inside_the_message_value_of_a_map_is_resolved_where_it_stands() {
    refused_at_load_and_at_send(
        IDENTITY,
        &json!({"attributes": {"a": {"string_list_value": {"values": {"$raw_enum": 1}}}}}),
        "`attributes[a].string_list_value.values` is repeated: `$raw_enum` is written on one element of it, not on the field",
    );
}

#[test]
fn a_map_key_that_is_spelt_like_a_form_is_a_key() {
    let frame = json!({"labels": {"$unset": "x"}});
    loads(IDENTITY, &frame);
    assert_eq!(
        bytes_of(IDENTITY, &frame),
        [
            0x1a, 0x0b, 0x0a, 0x06, b'$', b'u', b'n', b's', b'e', b't', 0x12, 0x01, b'x'
        ]
    );
    let frame = json!({"labels": {"$raw_enum": "y"}});
    loads(IDENTITY, &frame);
    assert_eq!(
        bytes_of(IDENTITY, &frame),
        [
            0x1a, 0x0e, 0x0a, 0x09, b'$', b'r', b'a', b'w', b'_', b'e', b'n', b'u', b'm', 0x12,
            0x01, b'y'
        ]
    );
}

#[test]
fn a_bare_number_on_an_enum_field_that_the_proto_names_is_refused_with_the_name() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"code": 1}}}),
        "`final.outcome.code` is `OK` for 1: write the name, a bare number is not accepted on an enum field",
    );
}

#[test]
fn a_bare_zero_on_an_enum_field_is_refused_with_the_name_of_zero() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"executed": 0}}}),
        "`final.outcome.executed` is `EXECUTED_UNSPECIFIED` for 0: write the name, a bare number is not accepted on an enum field",
    );
}

#[test]
fn a_bare_number_on_an_enum_field_that_the_proto_does_not_name_is_refused_with_the_form_to_write() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"code": 99}}}),
        "`final.outcome.code` holds the bare number 99: write `{$raw_enum: 99}` for a number the enum does not name",
    );
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"executed": -1}}}),
        "`final.outcome.executed` holds the bare number -1: write `{$raw_enum: -1}` for a number the enum does not name",
    );
}

#[test]
fn a_bare_number_on_an_enum_field_is_refused_in_a_list_and_beyond_32_bits() {
    refused_at_load_and_at_send(
        HEARTBEAT_ACK,
        &json!({"attempts": [{"state": 3}]}),
        "`attempts[0].state` is `GONE` for 3: write the name, a bare number is not accepted on an enum field",
    );
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"code": 4_294_967_296_i64}}}),
        "`final.outcome.code` holds the bare number 4294967296: write `{$raw_enum: 4294967296}` for a number the enum does not name",
    );
}

#[test]
fn a_name_on_an_enum_field_that_the_enum_does_not_have_is_refused() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"code": "NOPE"}}}),
        "`final.outcome.code` is `NOPE`, which the enum `ostrel.gateway.v1.OutcomeCode` does not name: write the name of a value, or `{$raw_enum: N}` for a number it does not name",
    );
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"code": "99"}}}),
        "`final.outcome.code` is `99`, which the enum `ostrel.gateway.v1.OutcomeCode` does not name: write the name of a value, or `{$raw_enum: N}` for a number it does not name",
    );
}

#[test]
fn an_unset_on_a_field_with_no_presence_is_refused_with_what_to_write() {
    let reason = |path: &str| {
        format!(
            "`$unset` on `{path}`: a field with no presence is encoded the same unset as at its default, so write its default or leave the key out"
        )
    };
    for (frame, path) in [
        (
            json!({"final": {"outcome": {"detail": {"$unset": true}}}}),
            "final.outcome.detail",
        ),
        (
            json!({"final": {"outcome": {"code": {"$unset": true}}}}),
            "final.outcome.code",
        ),
        (
            json!({"final": {"outcome": {"attempts": {"$unset": true}}}}),
            "final.outcome.attempts",
        ),
        (
            json!({"final": {"payload": {"$unset": true}}}),
            "final.payload",
        ),
        (
            json!({"final": {"branches": {"$unset": true}}}),
            "final.branches",
        ),
    ] {
        refused_at_load_and_at_send(SERVER_FRAME, &frame, &reason(path));
    }
}

#[test]
fn an_unset_on_a_field_with_presence_is_the_field_left_out() {
    let cases = [
        (
            SERVER_FRAME,
            json!({"final": {"outcome": {"$unset": true}}}),
            json!({"final": {}}),
        ),
        (SERVER_FRAME, json!({"final": {"$unset": true}}), json!({})),
        (
            SERVER_FRAME,
            json!({"progress": {"percent": {"$unset": true}}}),
            json!({"progress": {}}),
        ),
        (
            CLIENT_FRAME,
            json!({"header": {"payload": {"$unset": true}}}),
            json!({"header": {}}),
        ),
    ];
    for (type_name, unset, left_out) in cases {
        loads(type_name, &unset);
        assert_eq!(bytes_of(type_name, &unset), bytes_of(type_name, &left_out));
    }
}

#[test]
fn a_field_left_unset_differs_on_the_wire_from_the_same_field_set_to_its_default() {
    assert_eq!(
        bytes_of(
            SERVER_FRAME,
            &json!({"progress": {"percent": {"$unset": true}}})
        ),
        [0x22, 0x00]
    );
    assert_eq!(
        bytes_of(SERVER_FRAME, &json!({"progress": {"percent": 0}})),
        [0x22, 0x02, 0x08, 0x00]
    );
    assert_eq!(
        bytes_of(
            CLIENT_FRAME,
            &json!({"header": {"payload": {"$unset": true}}})
        ),
        [0x0a, 0x00]
    );
    assert_eq!(
        bytes_of(CLIENT_FRAME, &json!({"header": {"payload": ""}})),
        [0x0a, 0x02, 0x12, 0x00]
    );
}

#[test]
fn an_unset_for_an_element_of_a_list_or_a_value_of_a_map_is_refused_at_that_element() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"branches": [{"$unset": true}]}}),
        "`$unset` on `final.branches[0]`: an element of a repeated field or a value of a map cannot be unset, leave it out",
    );
    refused_at_load_and_at_send(
        IDENTITY,
        &json!({"labels": {"a": {"$unset": true}}}),
        "`$unset` on `labels[a]`: an element of a repeated field or a value of a map cannot be unset, leave it out",
    );
}

#[test]
fn a_field_the_message_does_not_have_is_refused_at_load_with_its_path_and_message() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"nope": {"$raw_enum": 99}}}}),
        "`final.outcome.nope` is no field of `ostrel.gateway.v1.Outcome`",
    );
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"code": {"$raw_enum": 99}, "nope": 1}}}),
        "`final.outcome.nope` is no field of `ostrel.gateway.v1.Outcome`",
    );
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"nope": 1}),
        "`nope` is no field of `ostrel.gateway.v1.InvokeServerFrame`",
    );
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"branches": [{"nope": 1}]}}),
        "`final.branches[0].nope` is no field of `ostrel.gateway.v1.BranchResult`",
    );
}

#[test]
fn a_field_written_by_its_camel_case_name_is_checked_like_one_written_by_its_proto_name() {
    refused_at_load_and_at_send(
        SERVER_FRAME,
        &json!({"final": {"outcome": {"rejectReason": {"$raw_enum": 3}}}}),
        "`final.outcome.rejectReason` is `INVALID_ARGUMENT` for 3: write the name, `$raw_enum` is only for a number the enum does not name",
    );
    let frame = json!({"final": {"outcome": {"rejectReason": {"$raw_enum": 99}}}});
    loads(SERVER_FRAME, &frame);
    assert_eq!(
        bytes_of(SERVER_FRAME, &frame),
        [0x32, 0x04, 0x0a, 0x02, 0x18, 0x63]
    );
}
