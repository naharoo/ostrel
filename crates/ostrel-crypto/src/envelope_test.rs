use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};

use super::*;
use crate::DekPlain;

const DEK_ID: &str = "d_018f6b2a-0000-7000-8000-000000000001";

fn key() -> DekPlain {
    DekPlain::from_bytes([0x42; DekPlain::LEN])
}

fn context(purpose: Purpose, seq: u64) -> EnvelopeContext<'static> {
    EnvelopeContext {
        call_id: "c_018f6b2a-0000-7000-8000-0000000000c1",
        op_id: "acme.orders.v1/Create",
        purpose,
        seq,
    }
}

fn request() -> EnvelopeContext<'static> {
    context(Purpose::Request, 0)
}

fn sealed(plaintext: &[u8]) -> Vec<u8> {
    seal(&key(), ProviderId::Static, DEK_ID, &request(), plaintext).expect("the plaintext seals")
}

fn opened(bytes: &[u8], ctx: &EnvelopeContext<'_>) -> Result<Vec<u8>, EnvelopeError> {
    Envelope::parse(bytes)?.open(&key(), ctx)
}

const HEADER_PREFIX: usize = 3;
const NONCE: usize = 12;
const TAG: usize = 16;

#[test]
fn the_nine_purposes_have_the_names_the_associated_data_carries() {
    let names: Vec<&str> = Purpose::ALL.iter().map(|purpose| purpose.name()).collect();

    assert_eq!(
        names,
        [
            "request",
            "result",
            "app_error",
            "item_up",
            "item_down",
            "metadata",
            "forward",
            "token",
            "user_attributes",
        ]
    );
}

#[test]
fn a_sealed_payload_opens_to_the_same_bytes_for_every_purpose() {
    for purpose in Purpose::ALL {
        let ctx = context(purpose, 0);
        let bytes = seal(&key(), ProviderId::Static, DEK_ID, &ctx, b"the payload").expect("seals");

        assert_eq!(
            opened(&bytes, &ctx).expect("opens"),
            b"the payload",
            "{purpose:?}"
        );
    }
}

#[test]
fn the_envelope_is_version_provider_dek_id_length_dek_id_nonce_then_ciphertext_and_tag() {
    let bytes = sealed(b"abc");

    assert_eq!(bytes[0], 0x01);
    assert_eq!(bytes[1], 1);
    assert_eq!(usize::from(bytes[2]), DEK_ID.len());
    assert_eq!(
        &bytes[HEADER_PREFIX..HEADER_PREFIX + DEK_ID.len()],
        DEK_ID.as_bytes()
    );
    assert_eq!(
        bytes.len(),
        HEADER_PREFIX + DEK_ID.len() + NONCE + 3 + TAG,
        "nothing else is written"
    );
}

#[test]
fn the_aws_kms_provider_is_byte_two() {
    let bytes = seal(&key(), ProviderId::AwsKms, DEK_ID, &request(), b"x").expect("seals");

    assert_eq!(bytes[1], 2);
    assert_eq!(
        Envelope::parse(&bytes).expect("parses").provider(),
        ProviderId::AwsKms
    );
}

#[test]
fn the_associated_data_is_the_version_tag_call_op_purpose_and_seq_joined_by_nul() {
    let ctx = context(Purpose::ItemUp, 17);
    let bytes = seal(&key(), ProviderId::Static, DEK_ID, &ctx, b"item").expect("seals");
    let nonce_at = HEADER_PREFIX + DEK_ID.len();
    let nonce =
        Nonce::try_assume_unique_for_key(&bytes[nonce_at..nonce_at + NONCE]).expect("12 bytes");
    let mut in_out = bytes[nonce_at + NONCE..].to_vec();
    let expected =
        b"ostrel-v1\0c_018f6b2a-0000-7000-8000-0000000000c1\0acme.orders.v1/Create\0item_up\x0017";

    let plaintext =
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key().as_bytes()).expect("32 bytes"))
            .open_in_place(nonce, Aad::from(&expected[..]), &mut in_out)
            .expect("opens with exactly that associated data");

    assert_eq!(plaintext, b"item");
}

#[test]
fn two_seals_of_the_same_payload_use_different_nonces() {
    let nonce_at = HEADER_PREFIX + DEK_ID.len();
    let first = sealed(b"same");
    let second = sealed(b"same");

    assert_ne!(
        first[nonce_at..nonce_at + NONCE],
        second[nonce_at..nonce_at + NONCE]
    );
    assert_ne!(first, second);
}

#[test]
fn an_empty_payload_seals_and_opens_to_nothing() {
    let bytes = sealed(b"");

    assert_eq!(bytes.len(), HEADER_PREFIX + DEK_ID.len() + NONCE + TAG);
    assert_eq!(opened(&bytes, &request()).expect("opens"), b"");
}

#[test]
fn a_ciphertext_moved_to_another_call_does_not_open() {
    let bytes = sealed(b"secret");
    let other = EnvelopeContext {
        call_id: "c_018f6b2a-0000-7000-8000-0000000000c2",
        ..request()
    };

    assert_eq!(
        opened(&bytes, &other),
        Err(EnvelopeError::AuthenticationFailed)
    );
}

#[test]
fn a_ciphertext_moved_to_another_op_does_not_open() {
    let bytes = sealed(b"secret");
    let other = EnvelopeContext {
        op_id: "acme.orders.v1/Cancel",
        ..request()
    };

    assert_eq!(
        opened(&bytes, &other),
        Err(EnvelopeError::AuthenticationFailed)
    );
}

#[test]
fn a_ciphertext_moved_to_another_purpose_does_not_open() {
    let bytes = sealed(b"secret");

    assert_eq!(
        opened(&bytes, &context(Purpose::Result, 0)),
        Err(EnvelopeError::AuthenticationFailed)
    );
}

#[test]
fn a_ciphertext_moved_to_another_position_does_not_open() {
    let ctx = context(Purpose::ItemDown, 4);
    let bytes = seal(&key(), ProviderId::Static, DEK_ID, &ctx, b"item").expect("seals");

    assert_eq!(
        opened(&bytes, &context(Purpose::ItemDown, 5)),
        Err(EnvelopeError::AuthenticationFailed)
    );
    assert_eq!(
        opened(&bytes, &ctx).expect("its own position opens"),
        b"item"
    );
}

#[test]
fn a_flipped_bit_in_the_ciphertext_or_the_tag_does_not_open() {
    let bytes = sealed(b"secret");
    for position in [HEADER_PREFIX + DEK_ID.len() + NONCE, bytes.len() - 1] {
        let mut tampered = bytes.clone();
        tampered[position] ^= 1;

        assert_eq!(
            opened(&tampered, &request()),
            Err(EnvelopeError::AuthenticationFailed),
            "byte {position}"
        );
    }
}

#[test]
fn a_flipped_bit_in_the_nonce_does_not_open() {
    let mut bytes = sealed(b"secret");
    bytes[HEADER_PREFIX + DEK_ID.len()] ^= 1;

    assert_eq!(
        opened(&bytes, &request()),
        Err(EnvelopeError::AuthenticationFailed)
    );
}

#[test]
fn another_key_does_not_open() {
    let bytes = sealed(b"secret");
    let other = DekPlain::from_bytes([0x43; DekPlain::LEN]);

    assert_eq!(
        Envelope::parse(&bytes)
            .expect("parses")
            .open(&other, &request()),
        Err(EnvelopeError::AuthenticationFailed)
    );
}

#[test]
fn a_dek_id_of_two_hundred_fifty_five_bytes_round_trips() {
    let dek_id = "d".repeat(255);
    let bytes = seal(&key(), ProviderId::Static, &dek_id, &request(), b"x").expect("seals");
    let envelope = Envelope::parse(&bytes).expect("parses");

    assert_eq!(bytes[2], 255);
    assert_eq!(envelope.dek_id(), dek_id);
    assert_eq!(envelope.open(&key(), &request()).expect("opens"), b"x");
}

#[test]
fn a_dek_id_of_two_hundred_fifty_six_bytes_is_refused_at_seal() {
    let dek_id = "d".repeat(256);

    assert_eq!(
        seal(&key(), ProviderId::Static, &dek_id, &request(), b"x"),
        Err(SealError::DekIdTooLong { len: 256 })
    );
}

#[test]
fn an_empty_dek_id_is_refused_at_seal() {
    assert_eq!(
        seal(&key(), ProviderId::Static, "", &request(), b"x"),
        Err(SealError::EmptyDekId)
    );
}

#[test]
fn the_parsed_envelope_names_its_provider_and_dek_id() {
    let bytes = sealed(b"x");
    let envelope = Envelope::parse(&bytes).expect("parses");

    assert_eq!(envelope.provider(), ProviderId::Static);
    assert_eq!(envelope.dek_id(), DEK_ID);
}

#[test]
fn every_prefix_shorter_than_the_smallest_envelope_is_truncated() {
    let bytes = sealed(b"");
    for length in 0..bytes.len() {
        assert_eq!(
            Envelope::parse(&bytes[..length]).map(|_| ()),
            Err(EnvelopeError::Truncated),
            "{length} bytes"
        );
    }
    assert!(Envelope::parse(&bytes).is_ok());
}

#[test]
fn another_version_than_one_is_refused_with_the_version_it_found() {
    for version in [0u8, 2, 255] {
        let mut bytes = sealed(b"x");
        bytes[0] = version;

        assert_eq!(
            Envelope::parse(&bytes).map(|_| ()),
            Err(EnvelopeError::UnsupportedVersion { found: version })
        );
    }
}

#[test]
fn a_provider_byte_other_than_one_or_two_is_refused() {
    for provider in [0u8, 3, 255] {
        let mut bytes = sealed(b"x");
        bytes[1] = provider;

        assert_eq!(
            Envelope::parse(&bytes).map(|_| ()),
            Err(EnvelopeError::UnknownProvider { found: provider })
        );
    }
}

#[test]
fn a_dek_id_that_is_not_utf8_is_refused() {
    let mut bytes = sealed(b"x");
    bytes[HEADER_PREFIX] = 0xff;

    assert_eq!(
        Envelope::parse(&bytes).map(|_| ()),
        Err(EnvelopeError::DekIdNotUtf8)
    );
}

#[test]
fn a_dek_id_length_of_zero_is_refused() {
    let mut bytes = sealed(b"x");
    bytes[2] = 0;

    assert_eq!(
        Envelope::parse(&bytes).map(|_| ()),
        Err(EnvelopeError::EmptyDekId)
    );
}

#[test]
fn a_payload_grows_by_the_overhead_a_listeners_message_floor_counts_when_sealed()
{
    let longest_id = "d".repeat(255);

    let bytes = seal(
        &key(),
        ProviderId::Static,
        &longest_id,
        &request(),
        b"payload",
    )
    .expect("seals");

    assert_eq!(
        u64::try_from(bytes.len() - b"payload".len()).expect("fits"),
        ostrel_config::SEALED_PAYLOAD_OVERHEAD_BYTES,
        "the envelope grows a payload by what the listener floor counts for it, at most and at the longest DEK id"
    );
}
