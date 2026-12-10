use super::*;

const SPELLED: &str = "00f067aa0ba902b7";
const BYTES: [u8; 8] = [0x00, 0xf0, 0x67, 0xaa, 0x0b, 0xa9, 0x02, 0xb7];

#[test]
fn a_span_id_keeps_its_eight_bytes() {
    let span_id = SpanId::try_from(BYTES).unwrap();

    assert_eq!(span_id.as_bytes(), &BYTES);
}

#[test]
fn the_smallest_and_the_largest_span_id_are_accepted() {
    assert_eq!(
        SpanId::try_from([0, 0, 0, 0, 0, 0, 0, 1])
            .unwrap()
            .as_bytes(),
        &[0, 0, 0, 0, 0, 0, 0, 1]
    );
    assert_eq!(SpanId::try_from([0xff; 8]).unwrap().as_bytes(), &[0xff; 8]);
}

#[test]
fn a_span_id_of_zero_bytes_is_refused() {
    assert_eq!(SpanId::try_from([0_u8; 8]), Err(SpanIdError::AllZero));
}

#[test]
fn a_slice_of_another_length_is_refused() {
    assert_eq!(
        SpanId::try_from(&BYTES[..7]),
        Err(SpanIdError::Length { found: 7 })
    );
    assert_eq!(
        SpanId::try_from(&[1_u8; 9][..]),
        Err(SpanIdError::Length { found: 9 })
    );
    assert_eq!(
        SpanId::try_from(&[][..]),
        Err(SpanIdError::Length { found: 0 })
    );
}

#[test]
fn a_slice_of_eight_bytes_is_accepted() {
    assert_eq!(
        SpanId::try_from(&BYTES[..]).unwrap(),
        SpanId::try_from(BYTES).unwrap()
    );
}

#[test]
fn a_slice_of_eight_zero_bytes_is_refused() {
    assert_eq!(SpanId::try_from(&[0_u8; 8][..]), Err(SpanIdError::AllZero));
}

#[test]
fn a_span_id_is_displayed_as_sixteen_lowercase_hex_digits() {
    assert_eq!(SpanId::try_from(BYTES).unwrap().to_string(), SPELLED);
    assert_eq!(
        SpanId::try_from([0, 0, 0, 0, 0, 0, 0, 1])
            .unwrap()
            .to_string(),
        "0000000000000001"
    );
}

#[test]
fn a_span_id_parses_from_its_display() {
    assert_eq!(SPELLED.parse::<SpanId>().unwrap().as_bytes(), &BYTES);
}

#[test]
fn a_span_id_that_is_not_sixteen_lowercase_hex_digits_is_refused() {
    for text in [
        "",
        "00f067aa0ba902b",
        "00f067aa0ba902b7a",
        "00F067AA0BA902B7",
        "00f067aa0ba902bg",
        " 0f067aa0ba902b7",
    ] {
        assert_eq!(text.parse::<SpanId>(), Err(SpanIdError::NotHex), "{text:?}");
    }
}

#[test]
fn sixteen_zero_digits_are_refused() {
    assert_eq!(
        "0000000000000000".parse::<SpanId>(),
        Err(SpanIdError::AllZero)
    );
}

#[test]
fn a_span_id_error_becomes_an_invalid_backend_error() {
    let error = crate::BackendError::from(SpanIdError::AllZero);

    assert!(
        matches!(&error, crate::BackendError::Invalid { detail } if detail == "a span id must not be all zero"),
        "{error:?}"
    );
}
