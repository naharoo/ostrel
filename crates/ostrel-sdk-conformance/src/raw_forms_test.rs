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
