use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_registry::op_policy::IdempotencyKeySource;
use proptest::prelude::*;
use prost_reflect::{DynamicMessage, Value};

use super::*;
use crate::test_support::keyed_message;

fn field(path: &str) -> IdempotencyKeySource {
    IdempotencyKeySource::Field(path.to_owned())
}

fn key_of(
    source: &IdempotencyKeySource,
    request: &DynamicMessage,
    header: Option<&str>,
) -> Result<Option<String>, KeyError> {
    key_of_call(source, request, header).map(|key| key.map(|key| key.as_str().to_owned()))
}

fn reservation(id: &str) -> DynamicMessage {
    let mut request = keyed_message("Reservation");
    request.set_field_by_name("reservation_id", Value::String(id.to_owned()));
    request
}

#[test]
fn a_string_field_is_the_key_as_it_is() {
    assert_eq!(
        key_of(&field("reservation_id"), &reservation("res-1"), None),
        Ok(Some("res-1".to_owned()))
    );
}

#[test]
fn a_string_field_that_is_empty_or_unset_is_a_missing_key() {
    let unset = keyed_message("Reservation");

    for (what, request) in [("empty", reservation("")), ("unset", unset)] {
        assert_eq!(
            key_of(&field("reservation_id"), &request, None),
            Err(KeyError::FieldMissing {
                path: "reservation_id".to_owned()
            }),
            "{what}"
        );
    }
}

#[test]
fn a_bytes_field_is_the_key_in_base64url_without_padding() {
    let mut request = keyed_message("Filed");

    let keys = [vec![0xfb_u8, 0xff, 0xfe], vec![0xff, 0xff], vec![0xff]]
        .into_iter()
        .map(|digest| {
            request.set_field_by_name("digest", Value::Bytes(digest.into()));
            key_of(&field("digest"), &request, None)
        })
        .collect::<Vec<_>>();

    assert_eq!(
        keys,
        vec![
            Ok(Some("-__-".to_owned())),
            Ok(Some("__8".to_owned())),
            Ok(Some("_w".to_owned())),
        ]
    );
}

#[test]
fn a_bytes_field_that_is_empty_is_a_missing_key() {
    assert_eq!(
        key_of(&field("digest"), &keyed_message("Filed"), None),
        Err(KeyError::FieldMissing {
            path: "digest".to_owned()
        })
    );
}

#[test]
fn an_integer_field_is_the_key_in_decimal_and_zero_is_a_key() {
    let mut request = keyed_message("Sequenced");

    let keys = [0_u64, 7, u64::MAX].map(|sequence| {
        request.set_field_by_name("sequence", Value::U64(sequence));
        key_of(&field("sequence"), &request, None)
    });

    assert_eq!(
        keys,
        [
            Ok(Some("0".to_owned())),
            Ok(Some("7".to_owned())),
            Ok(Some("18446744073709551615".to_owned())),
        ]
    );
}

#[test]
fn every_integer_type_is_a_key_in_decimal_and_a_negative_one_keeps_its_sign() {
    let mut request = keyed_message("Numbered");
    request.set_field_by_name("small", Value::I32(-5));
    request.set_field_by_name("wide", Value::I64(i64::MIN));
    request.set_field_by_name("tiny", Value::U32(u32::MAX));
    request.set_field_by_name("fixed", Value::I32(-1));

    let keys = ["small", "wide", "tiny", "fixed"].map(|path| key_of(&field(path), &request, None));

    assert_eq!(
        keys,
        [
            Ok(Some("-5".to_owned())),
            Ok(Some("-9223372036854775808".to_owned())),
            Ok(Some("4294967295".to_owned())),
            Ok(Some("-1".to_owned())),
        ]
    );
}

#[test]
fn an_integer_field_with_presence_must_be_present_and_zero_present_is_a_key() {
    let mut request = keyed_message("Ticketed");

    let unset = key_of(&field("ticket"), &request, None);
    request.set_field_by_name("ticket", Value::U32(0));
    let zero = key_of(&field("ticket"), &request, None);

    assert_eq!(
        unset,
        Err(KeyError::FieldMissing {
            path: "ticket".to_owned()
        })
    );
    assert_eq!(zero, Ok(Some("0".to_owned())));
}

#[test]
fn a_field_behind_a_message_is_read_through_it_and_a_message_that_is_absent_is_a_missing_key() {
    let mut present = keyed_message("Deep");
    let inner_type = present
        .descriptor()
        .get_field_by_name("inner")
        .and_then(|field| field.kind().as_message().cloned())
        .expect("Deep has an inner message");
    let mut inner = DynamicMessage::new(inner_type);
    inner.set_field_by_name("ref", Value::String("deep-1".to_owned()));
    present.set_field_by_name("inner", Value::Message(inner));

    assert_eq!(
        key_of(&field("inner.ref"), &present, None),
        Ok(Some("deep-1".to_owned()))
    );
    assert_eq!(
        key_of(&field("inner.ref"), &keyed_message("Deep"), None),
        Err(KeyError::FieldMissing {
            path: "inner.ref".to_owned()
        })
    );
}

#[test]
fn an_integer_field_behind_a_message_that_is_absent_is_a_missing_key_not_zero() {
    let mut present = keyed_message("DeepNumbered");
    let inner_type = present
        .descriptor()
        .get_field_by_name("inner")
        .and_then(|field| field.kind().as_message().cloned())
        .expect("DeepNumbered has an inner message");
    present.set_field_by_name("inner", Value::Message(DynamicMessage::new(inner_type)));

    assert_eq!(
        key_of(&field("inner.count"), &present, None),
        Ok(Some("0".to_owned())),
        "a present message holding the default is the key 0"
    );
    assert_eq!(
        key_of(&field("inner.count"), &keyed_message("DeepNumbered"), None),
        Err(KeyError::FieldMissing {
            path: "inner.count".to_owned()
        }),
        "an absent message holds no key, not the key 0"
    );
}

#[test]
fn a_bytes_key_is_too_long_by_what_its_base64url_writes_not_by_its_own_length() {
    let mut request = keyed_message("Filed");
    let keys = [192_usize, 193].map(|length| {
        request.set_field_by_name("digest", Value::Bytes(vec![0xab; length].into()));
        key_of(&field("digest"), &request, None).map(|key| key.map(|key| key.as_str().len()))
    });

    assert_eq!(keys, [Ok(Some(256)), Err(KeyError::TooLong { bytes: 258 })]);
}

#[test]
fn a_multibyte_character_that_crosses_256_bytes_makes_a_key_too_long() {
    let fits = format!("{}é", "k".repeat(254));
    let crosses = format!("{}é", "k".repeat(255));
    let three_bytes_fit = format!("{}€", "k".repeat(253));
    let three_bytes_cross = format!("{}€", "k".repeat(254));

    assert_eq!(
        IdempotencyKey::parse(&fits).map(|key| key.as_str().len()),
        Ok(256)
    );
    assert_eq!(
        IdempotencyKey::parse(&crosses),
        Err(KeyError::TooLong { bytes: 257 })
    );
    assert_eq!(
        IdempotencyKey::parse(&three_bytes_fit).map(|key| key.as_str().len()),
        Ok(256)
    );
    assert_eq!(
        IdempotencyKey::parse(&three_bytes_cross),
        Err(KeyError::TooLong { bytes: 257 })
    );
}

#[test]
fn an_empty_key_in_the_header_is_an_empty_key_not_the_absence_of_one() {
    let stamped = keyed_message("Stamped");

    assert_eq!(
        key_of(&IdempotencyKeySource::Header, &stamped, Some("")),
        Err(KeyError::Empty),
        "a caller that sent an empty key is refused instead of silently losing the dedup it asked for"
    );
    assert_eq!(
        key_of(&IdempotencyKeySource::Header, &stamped, None),
        Ok(None)
    );
}

#[test]
fn a_key_from_the_header_of_an_op_that_reads_a_field_is_ignored_even_when_it_is_no_key() {
    let too_long = "k".repeat(300);

    assert_eq!(
        key_of(
            &field("reservation_id"),
            &reservation("res-1"),
            Some(too_long.as_str())
        ),
        Ok(Some("res-1".to_owned()))
    );
}

#[test]
fn a_header_source_takes_the_key_the_caller_sent_and_no_key_means_no_dedup() {
    let request = keyed_message("Stamped");

    assert_eq!(
        key_of(&IdempotencyKeySource::Header, &request, Some("stamp-1")),
        Ok(Some("stamp-1".to_owned()))
    );
    assert_eq!(
        key_of(&IdempotencyKeySource::Header, &request, None),
        Ok(None)
    );
}

#[test]
fn a_key_is_between_one_and_256_bytes_after_it_is_written() {
    let longest = "k".repeat(256);
    let too_long = "k".repeat(257);
    let multibyte_longest = "é".repeat(128);
    let multibyte_too_long = "é".repeat(129);

    assert_eq!(
        IdempotencyKey::parse("k").map(|key| key.as_str().len()),
        Ok(1)
    );
    assert_eq!(
        IdempotencyKey::parse(&longest).map(|key| key.as_str().len()),
        Ok(256)
    );
    assert_eq!(
        IdempotencyKey::parse(&multibyte_longest).map(|key| key.as_str().len()),
        Ok(256)
    );
    assert_eq!(IdempotencyKey::parse(""), Err(KeyError::Empty));
    assert_eq!(
        IdempotencyKey::parse(&too_long),
        Err(KeyError::TooLong { bytes: 257 })
    );
    assert_eq!(
        IdempotencyKey::parse(&multibyte_too_long),
        Err(KeyError::TooLong { bytes: 258 })
    );
}

#[test]
fn a_key_prints_so_a_control_character_is_refused_and_a_space_or_a_letter_of_any_script_is_not() {
    for refused in ["a\nb", "a\tb", "\u{0}", "a\u{7f}", "a\u{85}b", "\r"] {
        assert_eq!(
            IdempotencyKey::parse(refused),
            Err(KeyError::NotPrintable),
            "{refused:?}"
        );
    }
    for accepted in ["a b", "ключ-1", "鍵:1", "order/2027/01"] {
        assert_eq!(
            IdempotencyKey::parse(accepted).map(|key| key.as_str().to_owned()),
            Ok(accepted.to_owned()),
            "{accepted:?}"
        );
    }
}

#[test]
fn a_key_with_a_bidirectional_control_or_a_line_or_paragraph_separator_is_refused() {
    for refused in [
        "a\u{2028}b",
        "a\u{2029}b",
        "a\u{200e}b",
        "a\u{200f}b",
        "a\u{202a}b",
        "a\u{202b}b",
        "a\u{202c}b",
        "a\u{202d}b",
        "a\u{202e}b",
        "a\u{2066}b",
        "a\u{2067}b",
        "a\u{2068}b",
        "a\u{2069}b",
        "a\u{061c}b",
    ] {
        assert_eq!(
            IdempotencyKey::parse(refused),
            Err(KeyError::NotPrintable),
            "{refused:?}"
        );
    }
}

#[test]
fn a_key_that_is_written_wrongly_is_refused_by_a_field_source_too() {
    let too_long = "k".repeat(257);

    assert_eq!(
        key_of(&field("reservation_id"), &reservation(&too_long), None),
        Err(KeyError::TooLong { bytes: 257 })
    );
    assert_eq!(
        key_of(&field("reservation_id"), &reservation("a\nb"), None),
        Err(KeyError::NotPrintable)
    );
}

#[test]
fn each_way_a_key_can_be_wrong_says_so() {
    assert_eq!(
        [
            KeyError::Empty,
            KeyError::TooLong { bytes: 300 },
            KeyError::NotPrintable,
            KeyError::FieldMissing {
                path: "inner.ref".to_owned()
            },
        ]
        .map(|error| error.to_string()),
        [
            "the idempotency key is empty",
            "the idempotency key is 300 bytes, over the limit of 256 bytes",
            "the idempotency key holds a character that does not print",
            "the idempotency key field inner.ref is missing or empty",
        ]
    );
}

proptest! {
    #[test]
    fn any_printable_text_of_one_to_256_bytes_is_a_key_that_reads_back_as_it_was_written(
        text in "[ -~]{1,256}"
    ) {
        let key = IdempotencyKey::parse(&text).expect("printable text within the limit is a key");

        prop_assert_eq!(key.as_str(), text.as_str());
    }

    #[test]
    fn any_text_over_256_bytes_is_too_long_by_exactly_its_length(extra in 1_usize..400) {
        let text = "k".repeat(256 + extra);

        prop_assert_eq!(
            IdempotencyKey::parse(&text),
            Err(KeyError::TooLong { bytes: 256 + extra })
        );
    }

    #[test]
    fn any_text_with_a_control_character_is_refused(
        before in "[ -~]{0,20}",
        control in prop::char::range('\u{0}', '\u{1f}'),
        after in "[ -~]{0,20}",
    ) {
        let text = format!("{before}{control}{after}");

        prop_assert_eq!(IdempotencyKey::parse(&text), Err(KeyError::NotPrintable));
    }

    #[test]
    fn any_integer_is_a_key_in_decimal(sequence in any::<u64>()) {
        let mut request = keyed_message("Sequenced");
        request.set_field_by_name("sequence", Value::U64(sequence));

        prop_assert_eq!(
            key_of(&field("sequence"), &request, None),
            Ok(Some(sequence.to_string()))
        );
    }

    #[test]
    fn any_bytes_of_the_digest_field_are_a_key_of_base64url_that_decodes_back(
        digest in prop::collection::vec(any::<u8>(), 1..=190)
    ) {
        let mut request = keyed_message("Filed");
        request.set_field_by_name("digest", Value::Bytes(digest.clone().into()));

        let key = key_of(&field("digest"), &request, None).expect("a digest within the limit is a key");

        let text = key.expect("a digest is a key");
        prop_assert!(!text.contains('=') && !text.contains('+') && !text.contains('/'));
        prop_assert_eq!(
            URL_SAFE_NO_PAD.decode(&text)
                .expect("the key is base64url"),
            digest
        );
    }
}

#[test]
fn an_at_least_once_op_that_reads_its_key_from_the_header_requires_one() {
    let key = IdempotencyKey::parse("durable-1").unwrap();

    assert_eq!(
        require_key(Delivery::AtLeastOnce, &IdempotencyKeySource::Header, None),
        Err(KeyError::HeaderMissing)
    );
    assert_eq!(
        require_key(
            Delivery::AtLeastOnce,
            &IdempotencyKeySource::Header,
            Some(key.clone())
        ),
        Ok(Some(key))
    );
    assert_eq!(
        require_key(Delivery::AtMostOnce, &IdempotencyKeySource::Header, None),
        Ok(None),
        "an at-most-once call without a key claims none"
    );
}

#[test]
fn the_key_of_a_field_is_never_missing_for_delivery_to_find() {
    let key = IdempotencyKey::parse("res-1").unwrap();

    assert_eq!(
        require_key(
            Delivery::AtLeastOnce,
            &field("reservation_id"),
            Some(key.clone())
        ),
        Ok(Some(key))
    );
}
