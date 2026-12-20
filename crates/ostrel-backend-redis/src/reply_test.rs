use ostrel_backend::types::ForwardedToken;
use ostrel_gateway_proto::identifiers::GroupName;

use super::*;

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn fields(values: Vec<Value>) -> Fields {
    Fields::new(ScriptName::Members, Value::Array(values)).unwrap()
}

fn unexpected_reply(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn assert_unexpected(error: &BackendError, expected: &'static str, found: &str) {
    assert_eq!(
        unexpected_reply(error),
        &RedisBackendError::UnexpectedReply {
            script: "members",
            expected,
            found: found.to_owned(),
        }
    );
}

#[test]
fn says_whether_the_next_field_is_a_string_without_consuming_it() {
    let mut reply = fields(vec![text("a"), Value::Int(1), Value::Nil]);

    assert!(reply.next_is_bytes());
    assert_eq!(reply.text().unwrap(), "a");
    assert!(!reply.next_is_bytes());
    assert_eq!(reply.int().unwrap(), 1);
    assert!(!reply.next_is_bytes());
    reply.next("anything").unwrap();
    assert!(!reply.next_is_bytes());
}

#[test]
fn reads_fields_in_order() {
    let mut reply = fields(vec![
        text("blue"),
        Value::Int(7),
        Value::BulkString(vec![0, 255]),
    ]);

    assert_eq!(reply.text().unwrap(), "blue");
    assert_eq!(reply.int().unwrap(), 7);
    assert_eq!(reply.bytes().unwrap(), Bytes::from_static(&[0, 255]));
    assert!(reply.is_empty());
    reply.finish().unwrap();
}

#[test]
fn a_reply_that_is_not_an_array_is_unexpected() {
    let error = Fields::new(ScriptName::Members, Value::Int(1)).unwrap_err();

    assert_unexpected(&error, "an array", "int(1)");
}

#[test]
fn a_missing_field_is_unexpected() {
    let error = fields(Vec::new()).text().unwrap_err();

    assert_unexpected(&error, "a string", "nil");
}

#[test]
fn an_integer_where_text_belongs_is_unexpected() {
    let error = fields(vec![Value::Int(3)]).bytes().unwrap_err();

    assert_unexpected(&error, "a string", "int(3)");
}

#[test]
fn text_where_an_integer_belongs_is_unexpected() {
    let error = fields(vec![text("3")]).int().unwrap_err();

    assert_unexpected(&error, "an integer", "bulk-string(<1 bytes>)");
}

#[test]
fn text_must_be_utf8() {
    let error = fields(vec![Value::BulkString(vec![0xff])])
        .text()
        .unwrap_err();

    assert_unexpected(&error, "UTF-8 text", "bulk-string(<1 bytes>)");
}

#[test]
fn parses_text_into_a_value_type() {
    let group: GroupName = fields(vec![text("blue")]).parse().unwrap();

    assert_eq!(group, GroupName::try_from("blue").unwrap());
}

#[test]
fn text_that_does_not_parse_is_unexpected() {
    let error = fields(vec![text("Blue!")])
        .parse::<GroupName>()
        .unwrap_err();

    assert_unexpected(
        &error,
        "ostrel_gateway_proto::identifiers::group::GroupName",
        "bulk-string(<5 bytes>)",
    );
}

#[test]
fn a_number_must_fit_its_type() {
    let mut reply = fields(vec![Value::Int(4_294_967_295), Value::Int(4_294_967_296)]);

    assert_eq!(reply.number::<u32>().unwrap(), u32::MAX);
    let error = reply.number::<u32>().unwrap_err();
    assert_unexpected(&error, "u32", "int(4294967296)");
}

#[test]
fn a_backend_time_is_never_before_the_epoch() {
    let mut reply = fields(vec![Value::Int(5), Value::Int(-1)]);

    assert_eq!(reply.ts().unwrap(), Ts::try_from(5).unwrap());
    let error = reply.ts().unwrap_err();
    assert_unexpected(&error, "a backend time", "int(-1)");
}

#[test]
fn reads_nested_arrays_as_rows() {
    let reply = fields(vec![
        Value::Array(vec![text("blue")]),
        Value::Array(vec![text("green")]),
    ]);

    let groups: Vec<String> = reply
        .rows()
        .unwrap()
        .into_iter()
        .map(|mut row| row.text().unwrap())
        .collect();

    assert_eq!(groups, ["blue", "green"]);
}

#[test]
fn a_row_that_is_not_an_array_is_unexpected() {
    let error = fields(vec![text("blue")]).rows().unwrap_err();

    assert_unexpected(&error, "an array", "bulk-string(<4 bytes>)");
}

#[test]
fn fields_left_over_are_unexpected() {
    let error = fields(vec![text("extra")]).finish().unwrap_err();

    assert_unexpected(&error, "no more fields", "bulk-string(<5 bytes>)");
}

#[test]
fn an_unknown_tag_is_unexpected() {
    let error = fields(Vec::new()).unknown_tag("surprise");

    assert_unexpected(&error, "a known reply tag", "\"surprise\"");
}

#[test]
fn a_tag_too_long_to_be_one_is_described_by_its_length() {
    let long = "x".repeat(MAX_SHOWN_WORD + 1);

    let error = fields(Vec::new()).unknown_tag(&long);

    assert_unexpected(
        &error,
        "a known reply tag",
        &format!("bulk-string(<{} bytes>)", long.len()),
    );
}

#[test]
fn an_unexpected_reply_names_the_script_and_what_was_expected() {
    let error = RedisBackendError::UnexpectedReply {
        script: "members",
        expected: "an integer",
        found: "nil".to_owned(),
    };

    assert_eq!(
        error.to_string(),
        "the `members` script replied nil where the adapter expected an integer"
    );
}

#[test]
fn decodes_a_stored_call_record() {
    use prost::Message as _;
    let record = crate::test_support::sample_call().record;
    let mut reply = fields(vec![Value::BulkString(record.encode_to_vec())]);

    assert_eq!(reply.call_record_init().unwrap(), record);
}

#[test]
fn a_stored_call_record_that_does_not_decode_is_unexpected() {
    let mut reply = fields(vec![Value::BulkString(vec![0xff])]);

    let error = reply.call_record_init().unwrap_err();

    assert_unexpected(
        &error,
        "an encoded ostrel.internal.v1.CallRecordInit",
        "bulk-string(<1 bytes>)",
    );
}

#[test]
fn an_attempt_number_is_positive() {
    let mut reply = fields(vec![Value::Int(3), Value::Int(0)]);

    assert_eq!(
        reply.attempt_number().unwrap(),
        ostrel_gateway_proto::identifiers::AttemptNumber::try_from(3).unwrap()
    );
    let error = reply.attempt_number().unwrap_err();
    assert_unexpected(&error, "an attempt number", "int(0)");
}

#[test]
fn a_forwarded_token_is_read_whole_and_empty_text_is_none() {
    let mut reply = fields(vec![text("eyJ.payload.signature"), text("")]);

    assert_eq!(
        reply.forwarded_token().unwrap(),
        Some(ForwardedToken::new(Bytes::from_static(
            b"eyJ.payload.signature"
        )))
    );
    assert_eq!(reply.forwarded_token().unwrap(), None);
}

#[test]
fn a_forwarded_token_that_is_not_text_is_reported_without_its_value() {
    for (found, described) in [
        (Value::Int(7), "int(7)"),
        (
            Value::Array(vec![text("eyJ.the-secret-payload.signature")]),
            "array(<1 items>)",
        ),
        (Value::Nil, "nil"),
    ] {
        let mut reply = fields(vec![found]);

        let error = reply.forwarded_token().unwrap_err();

        assert_unexpected(&error, "a forwarded token", described);
        assert!(!error.to_string().contains("secret"), "{error}");
    }
}

const SECRET: &str = "eyJhbGciOiJSUzI1NiJ9.the-secret-payload.the-secret-signature";

#[test]
fn a_string_found_where_something_else_belongs_is_described_by_its_length_and_never_its_contents() {
    let wrong_readers: [fn(&mut Fields) -> BackendError; 3] = [
        |reply| reply.int().unwrap_err(),
        |reply| reply.nested().unwrap_err(),
        |reply| reply.ts().unwrap_err(),
    ];
    for read in wrong_readers {
        let mut reply = fields(vec![text(SECRET)]);

        let error = read(&mut reply);

        let described = format!("bulk-string(<{} bytes>)", SECRET.len());
        let RedisBackendError::UnexpectedReply { found, .. } = unexpected_reply(&error) else {
            panic!("an unexpected reply: {error:?}");
        };
        assert_eq!(found, &described);
        assert!(!error.to_string().contains("secret"), "{error}");
    }
}

#[test]
fn a_field_left_over_is_described_by_its_length_and_never_its_contents() {
    let reply = fields(vec![text(SECRET)]);

    let error = reply.finish().unwrap_err();

    assert_unexpected(
        &error,
        "no more fields",
        &format!("bulk-string(<{} bytes>)", SECRET.len()),
    );
    assert!(!error.to_string().contains("secret"), "{error}");
}

#[test]
fn text_that_cannot_be_read_as_what_it_should_be_is_described_by_its_length_and_never_its_contents()
{
    let mut reply = fields(vec![text(SECRET)]);

    let error = reply.parse::<u32>().unwrap_err();

    assert_unexpected(
        &error,
        "u32",
        &format!("bulk-string(<{} bytes>)", SECRET.len()),
    );
    assert!(!error.to_string().contains("secret"), "{error}");
}

#[test]
fn a_nested_value_is_described_by_its_kind_and_size_and_a_status_by_its_length() {
    let mut reply = fields(vec![Value::Array(vec![text(SECRET), text("b")])]);

    let error = reply.int().unwrap_err();

    assert_unexpected(&error, "an integer", "array(<2 items>)");
    assert!(!error.to_string().contains("secret"), "{error}");
}

#[test]
fn printing_the_fields_of_a_reply_shows_no_value_of_it() {
    let reply = fields(vec![text("a-forwarded-user-token"), Value::Int(7)]);

    let printed = format!("{reply:?}");

    assert!(!printed.contains("a-forwarded-user-token"), "{printed}");
    assert!(!printed.contains('7'), "{printed}");
    assert!(
        printed.contains("Members"),
        "the script is named: {printed}"
    );
    assert!(printed.contains("remaining: 2"), "{printed}");
}

#[test]
fn printing_the_nested_fields_of_a_reply_shows_no_value_of_them() {
    let mut reply = fields(vec![Value::Array(vec![text("a-forwarded-user-token")])]);

    let nested = reply.nested().unwrap();

    assert!(!format!("{nested:?}").contains("a-forwarded-user-token"));
}

#[test]
fn a_word_the_script_writes_is_shown_so_that_fields_of_one_length_are_told_apart() {
    for word in [
        "PAUSED",
        "QUEUED",
        "FAILED",
        "acme.orders.v1.Orders/Create",
        "",
    ] {
        let error = fields(Vec::new()).unexpected_word("a call state", word);

        assert_unexpected(&error, "a call state", &format!("{word:?}"));
    }
}

#[test]
fn a_word_is_shown_up_to_the_limit_and_described_by_its_length_beyond_it() {
    let at_the_limit = "w".repeat(MAX_SHOWN_WORD);
    let over_it = "w".repeat(MAX_SHOWN_WORD + 1);

    let shown = fields(Vec::new()).unexpected_word("a word", &at_the_limit);
    let described = fields(Vec::new()).unexpected_word("a word", &over_it);

    assert_unexpected(&shown, "a word", &format!("{at_the_limit:?}"));
    assert_unexpected(
        &described,
        "a word",
        &format!("bulk-string(<{} bytes>)", over_it.len()),
    );
}

#[test]
fn text_that_is_no_word_is_described_by_its_length() {
    for text in [
        "two words",
        "line\nbreak",
        "tab\tbed",
        "escape\u{1b}[31m",
        "naïve",
    ] {
        let error = fields(Vec::new()).unexpected_word("a call state", text);

        assert_unexpected(
            &error,
            "a call state",
            &format!("bulk-string(<{} bytes>)", text.len()),
        );
    }
}
