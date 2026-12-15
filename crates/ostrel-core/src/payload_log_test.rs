use std::cell::Cell;

use ostrel_proto::identifiers::CallId;
use prost::Message as _;
use prost_reflect::{ReflectMessage as _, Value};

use super::*;
use crate::json_transcoding::protobuf_to_json;
use crate::test_support::{Logs, keyed_message, logging, with_logger};

fn reservation() -> (MessageDescriptor, Vec<u8>) {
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
    assert!(lines[0].contains(r#"json={"sku":"A-1"}"#), "{}", lines[0]);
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
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(Level::INFO)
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

fn numbered(count: usize) -> DynamicMessage {
    let mut message = keyed_message("Tagged");
    message.set_field_by_name(
        "numbers",
        Value::List(vec![Value::U32(1); count]),
    );
    message
}

fn reservation_of(sku: &str) -> DynamicMessage {
    let mut message = keyed_message("Reservation");
    message.set_field_by_name("sku", Value::String(sku.to_owned()));
    message
}

#[test]
fn a_payload_over_the_wire_bound_is_shown_as_its_size_and_is_not_decoded() {
    let (descriptor, _bytes) = reservation();
    let garbage = vec![0xff; MAX_RENDERED_WIRE_BYTES + 1];

    assert_eq!(
        rendered(&descriptor, &garbage),
        "[a payload of 65537 bytes, too large to show]"
    );
}

#[test]
fn a_payload_of_exactly_the_wire_bound_is_decoded() {
    let (descriptor, _bytes) = reservation();
    let garbage = vec![0xff; MAX_RENDERED_WIRE_BYTES];

    assert_eq!(
        rendered(&descriptor, &garbage),
        "[a payload of 65536 bytes that does not decode]"
    );
}

#[test]
fn a_message_over_the_wire_bound_is_shown_as_its_size_without_rendering_it() {
    let message = numbered(10);

    let shown = shown(&message, MAX_RENDERED_WIRE_BYTES + 1);

    assert_eq!(shown.text, "[a payload of 65537 bytes, too large to show]");
    assert_eq!(shown.offered, 0, "nothing was serialised");
}

#[test]
fn a_text_of_exactly_the_limit_is_shown_whole_and_one_byte_more_is_cut_with_the_size_of_the_payload() {
    let base = shown(&reservation_of(""), 0).text.len();
    let exact = shown(&reservation_of(&"a".repeat(MAX_LOGGED_BYTES - base)), 5000);
    let over = shown(&reservation_of(&"a".repeat(MAX_LOGGED_BYTES - base + 1)), 5001);

    assert_eq!(exact.text.len(), MAX_LOGGED_BYTES);
    assert!(exact.text.ends_with("\"}"), "{}", exact.text);
    assert_eq!(over.text.len(), MAX_LOGGED_BYTES + "… [cut: 5001 bytes of protobuf]".len());
    assert!(over.text.ends_with("… [cut: 5001 bytes of protobuf]"), "{}", over.text);
}

#[test]
fn a_text_is_cut_on_a_character_boundary_and_says_how_large_the_payload_was() {
    let base = shown(&reservation_of(""), 0).text.len();
    let lead = if (MAX_LOGGED_BYTES - base) % 2 == 0 { "a" } else { "" };
    let message = reservation_of(&format!("{lead}{}", "é".repeat(3000)));
    let whole = String::from_utf8(protobuf_to_json(
        &message.descriptor(),
        &message.encode_to_vec(),
    ).expect("renders")).expect("is text");
    assert!(
        !whole.is_char_boundary(MAX_LOGGED_BYTES),
        "the limit falls inside a character"
    );

    let shown = shown(&message, 6010);

    assert_eq!(
        shown.text,
        format!("{}… [cut: 6010 bytes of protobuf]", &whole[..MAX_LOGGED_BYTES - 1])
    );
}

#[test]
fn rendering_stops_at_the_cut_and_never_builds_the_whole_text() {
    let message = numbered(60_000);
    let wire = message.encode_to_vec().len();
    assert!(wire <= MAX_RENDERED_WIRE_BYTES, "{wire}");

    let shown = shown(&message, wire);

    assert!(
        shown.offered <= MAX_LOGGED_BYTES + 16,
        "{} bytes were offered to the writer",
        shown.offered
    );
    assert!(
        shown.text.ends_with(&format!("… [cut: {wire} bytes of protobuf]")),
        "{}",
        &shown.text[shown.text.len() - 40..]
    );
}
