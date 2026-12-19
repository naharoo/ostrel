use super::*;

#[test]
fn the_vectors_of_rfc_4648_encode_as_the_rfc_writes_them() {
    for (bytes, encoded) in [
        (&b""[..], ""),
        (b"f", "Zg=="),
        (b"fo", "Zm8="),
        (b"foo", "Zm9v"),
        (b"foob", "Zm9vYg=="),
        (b"fooba", "Zm9vYmE="),
        (b"foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(encode(bytes), encoded);
    }
}

#[test]
fn the_standard_alphabet_has_plus_and_slash_for_the_last_two_digits() {
    assert_eq!(encode(&[0xfb, 0xff]), "+/8=");
    assert_eq!(encode(&[0xff, 0xff, 0xff]), "////");
    assert_eq!(encode(&[0x00, 0x00, 0x00]), "AAAA");
}

#[test]
fn every_byte_value_encodes_to_the_length_the_padding_rule_gives() {
    let bytes: Vec<u8> = (0..=255).collect();

    for length in 0..=bytes.len() {
        assert_eq!(encode(&bytes[..length]).len(), length.div_ceil(3) * 4);
    }
}
