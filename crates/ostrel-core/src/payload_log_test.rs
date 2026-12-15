use std::cell::Cell;

use ostrel_proto::identifiers::CallId;
use prost::Message as _;
use prost_reflect::{ReflectMessage as _, Value};

use super::*;
use crate::test_support::{keyed_message, logging, with_logger};

fn reservation() -> (prost_reflect::MessageDescriptor, Vec<u8>) {
    let mut message = keyed_message("Reservation");
    message.set_field_by_name("reservation_id", Value::String("r-1".to_owned()));
    message.set_field_by_name("sku", Value::String("A-1".to_owned()));
    (message.descriptor(), message.encode_to_vec())
}

fn context() -> CallLogContext {
    CallLogContext::of(CallId::generate())
}

#[test]
fn a_payload_that_decodes_is_shown_as_its_canonical_json() {
    let (descriptor, bytes) = reservation();

    assert_eq!(
        rendered(&descriptor, &bytes),
        r#"{"reservationId":"r-1","sku":"A-1"}"#
    );
}

#[test]
fn a_payload_that_does_not_decode_is_shown_as_its_size_and_never_as_its_bytes() {
    let (descriptor, _bytes) = reservation();

    assert_eq!(
        rendered(&descriptor, &[0xff, 0xff, 0xff]),
        "[a payload of 3 bytes that does not decode]"
    );
}

#[test]
fn a_text_of_exactly_the_limit_is_shown_whole_and_one_byte_more_is_cut_with_its_size() {
    let exact = "a".repeat(MAX_LOGGED_BYTES);
    let over = "a".repeat(MAX_LOGGED_BYTES + 1);

    assert_eq!(cut(&exact), exact);
    assert_eq!(
        cut(&over),
        format!("{}… [cut: 4097 bytes in all]", "a".repeat(MAX_LOGGED_BYTES))
    );
}

#[test]
fn a_text_is_cut_on_a_character_boundary() {
    let text = format!("a{}", "é".repeat(3000));
    assert!(
        !text.is_char_boundary(MAX_LOGGED_BYTES),
        "the limit falls inside a character"
    );

    let shown = cut(&text);

    assert_eq!(
        shown,
        format!(
            "a{}… [cut: 6001 bytes in all]",
            "é".repeat((MAX_LOGGED_BYTES - 2) / 2)
        )
    );
}

#[test]
fn a_payload_is_written_on_one_debug_line_with_the_call_context() {
    let (logs, _guard) = logging();
    let context = context();
    let rendering = Cell::new(0);

    log_payload(&context, PayloadLine::Request, 21, || {
        rendering.set(rendering.get() + 1);
        "{\"sku\":\"A-1\"}".to_owned()
    });

    assert_eq!(rendering.get(), 1);
    let lines = logs.lines_with("the request payload of a call");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("DEBUG"), "{}", lines[0]);
    assert!(
        lines[0].contains(r#"payload={"sku":"A-1"}"#),
        "{}",
        lines[0]
    );
    assert!(lines[0].contains("bytes=21"), "{}", lines[0]);
}

#[test]
fn each_kind_of_payload_has_its_own_message() {
    let (logs, _guard) = logging();

    for line in [
        PayloadLine::Request,
        PayloadLine::Response,
        PayloadLine::DeclaredError,
    ] {
        log_payload(&context(), line, 1, || "{}".to_owned());
    }

    for message in [
        "the request payload of a call",
        "the response payload of a call",
        "the declared error payload of a call",
    ] {
        assert_eq!(logs.lines_with(message).len(), 1, "{message}");
    }
}

#[test]
fn at_info_nothing_is_written_and_nothing_is_rendered() {
    let logs = crate::test_support::Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    let rendering = Cell::new(0);

    with_logger(subscriber, || {
        log_payload(&context(), PayloadLine::Response, 4, || {
            rendering.set(rendering.get() + 1);
            "{}".to_owned()
        });
        tracing::info!("a later line that was written");
    });

    assert_eq!(rendering.get(), 0, "the payload was not decoded");
    assert_eq!(
        logs.lines_with("the response payload of a call"),
        Vec::<String>::new()
    );
    assert_eq!(logs.lines_with("a later line that was written").len(), 1);
}
