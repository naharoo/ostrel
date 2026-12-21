use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, Final, InvokeClientFrame, InvokeServerFrame, Item, Outcome, OutcomeCode,
    invoke_client_frame, invoke_server_frame,
};
use prost::Message as _;
use serde_json::json;

use super::{FrameError, Messages};

const CLIENT_FRAME: &str = "ostrel.gateway.v1.InvokeClientFrame";
const SERVER_FRAME: &str = "ostrel.gateway.v1.InvokeServerFrame";

fn header_frame() -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(CallHeader {
            op: "acme.orders.v1.Orders/Create".to_owned(),
            timeout: Some(prost_types::Duration {
                seconds: 26,
                nanos: 500_000_000,
            }),
            payload: Some(b"hello".to_vec()),
            ..CallHeader::default()
        })),
    }
}

#[test]
fn a_client_frame_reads_as_json_with_proto_field_names() {
    let json = Messages::gateway()
        .to_json(CLIENT_FRAME, &header_frame().encode_to_vec())
        .unwrap();
    assert_eq!(json["header"]["op"], json!("acme.orders.v1.Orders/Create"));
    assert_eq!(json["header"]["timeout"], json!("26.500s"));
    assert_eq!(json["header"]["payload"], json!("aGVsbG8="));
}

#[test]
fn a_field_left_at_its_default_is_in_the_json_so_a_pattern_can_name_it() {
    let json = Messages::gateway()
        .to_json(CLIENT_FRAME, &header_frame().encode_to_vec())
        .unwrap();
    assert_eq!(json["header"]["idempotency_key"], json!(""));
    assert_eq!(json["header"]["max_attempts"], json!(0));
    assert_eq!(json["header"]["initial_credit_bytes"], json!("0"));
}

#[test]
fn a_message_field_nobody_set_is_missing_from_the_json() {
    let json = Messages::gateway()
        .to_json(CLIENT_FRAME, &header_frame().encode_to_vec())
        .unwrap();
    assert!(json["header"].get("trace").is_none(), "{json}");
    assert!(json.get("item").is_none(), "{json}");
}

#[test]
fn a_64_bit_integer_is_a_string_and_an_enum_is_its_name() {
    let frame = InvokeServerFrame {
        frame: Some(invoke_server_frame::Frame::Final(Final {
            outcome: Some(Outcome {
                code: OutcomeCode::Unavailable.into(),
                ..Outcome::default()
            }),
            ..Final::default()
        })),
    };
    let json = Messages::gateway()
        .to_json(SERVER_FRAME, &frame.encode_to_vec())
        .unwrap();
    assert_eq!(json["final"]["outcome"]["code"], json!("UNAVAILABLE"));
    let item = InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Item(Item {
            seq: u64::MAX,
            payload: Vec::new(),
        })),
    };
    let json = Messages::gateway()
        .to_json(CLIENT_FRAME, &item.encode_to_vec())
        .unwrap();
    assert_eq!(json["item"]["seq"], json!("18446744073709551615"));
}

#[test]
fn json_writes_back_to_the_frame_it_was_read_from() {
    let messages = Messages::gateway();
    let original = header_frame().encode_to_vec();
    let json = messages.to_json(CLIENT_FRAME, &original).unwrap();
    assert_eq!(messages.to_bytes(CLIENT_FRAME, &json).unwrap(), original);
}

#[test]
fn a_scenario_writes_a_frame_with_the_fields_it_cares_about() {
    let bytes = Messages::gateway()
        .to_bytes(
            SERVER_FRAME,
            &json!({"final": {"outcome": {"code": "OK"}, "payload": "aGk="}}),
        )
        .unwrap();
    let decoded = InvokeServerFrame::decode(bytes.as_slice()).unwrap();
    assert_eq!(
        decoded,
        InvokeServerFrame {
            frame: Some(invoke_server_frame::Frame::Final(Final {
                outcome: Some(Outcome {
                    code: OutcomeCode::Ok.into(),
                    ..Outcome::default()
                }),
                payload: b"hi".to_vec(),
                ..Final::default()
            }))
        }
    );
}

#[test]
fn a_name_that_is_no_message_is_refused() {
    assert_eq!(
        Messages::gateway().to_json("ostrel.gateway.v1.Nope", &[]),
        Err(FrameError::UnknownMessage(
            "ostrel.gateway.v1.Nope".to_owned()
        ))
    );
    assert_eq!(
        Messages::gateway().to_bytes("ostrel.gateway.v1.Nope", &json!({})),
        Err(FrameError::UnknownMessage(
            "ostrel.gateway.v1.Nope".to_owned()
        ))
    );
}

#[test]
fn bytes_that_are_no_message_are_refused_with_what_was_asked() {
    let error = Messages::gateway()
        .to_json(CLIENT_FRAME, &[0xff, 0xff])
        .unwrap_err();
    assert!(
        matches!(&error, FrameError::Undecodable { type_name, .. } if type_name == CLIENT_FRAME),
        "{error:?}"
    );
}

#[test]
fn json_with_a_field_the_message_has_not_is_refused_so_a_typo_in_a_scenario_fails() {
    let error = Messages::gateway()
        .to_bytes(CLIENT_FRAME, &json!({"header": {"opp": "x"}}))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the frame is no `ostrel.gateway.v1.InvokeClientFrame`: `header.opp` is no field of `ostrel.gateway.v1.CallHeader`"
    );
}
