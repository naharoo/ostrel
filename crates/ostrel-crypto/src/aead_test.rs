use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce as RingNonce, UnboundKey};
use zeroize::ZeroizeOnDrop;

use super::*;

const KEY: [u8; DekPlain::LEN] = [0x42; DekPlain::LEN];
const NONCE: Nonce = [7; NONCE_LEN];
const AAD: &[u8] = b"ostrel-v1\0call\0op\0request\x000";

fn dek() -> DekPlain {
    DekPlain::from_bytes(KEY)
}

fn ring_key() -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &KEY).expect("a 256-bit key"))
}

fn sealed_by_ring(plaintext: &[u8]) -> Vec<u8> {
    let mut in_out = plaintext.to_vec();
    ring_key()
        .seal_in_place_append_tag(
            RingNonce::assume_unique_for_key(NONCE),
            Aad::from(AAD),
            &mut in_out,
        )
        .expect("ring seals");
    in_out
}

/// The lengths that cross every boundary of a block of AES (16 bytes) and of a counter step.
const LENGTHS: [usize; 9] = [0, 1, 15, 16, 17, 255, 256, 4097, 65_536];

fn plaintext(len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| u8::try_from(index % 251).expect("below 251"))
        .collect()
}

#[test]
fn a_payload_the_cipher_seals_is_what_ring_seals_byte_for_byte() {
    for len in LENGTHS {
        let mut sealed = plaintext(len);

        Cipher::of(&dek())
            .seal(&NONCE, AAD, &mut sealed)
            .expect("the payload seals");

        assert_eq!(sealed, sealed_by_ring(&plaintext(len)), "{len} bytes");
    }
}

#[test]
fn a_payload_ring_sealed_opens_to_its_plaintext() {
    for len in LENGTHS {
        let mut sealed = sealed_by_ring(&plaintext(len));

        Cipher::of(&dek())
            .open(&NONCE, AAD, &mut sealed)
            .expect("the payload opens");

        assert_eq!(sealed, plaintext(len), "{len} bytes");
    }
}

#[test]
fn a_payload_that_does_not_authenticate_is_refused_whatever_changed() {
    let sealed = sealed_by_ring(b"a payload");
    let mut flipped_tag = sealed.clone();
    *flipped_tag.last_mut().expect("a tag") ^= 1;
    let mut flipped_text = sealed.clone();
    flipped_text[0] ^= 1;
    let mut truncated = sealed.clone();
    truncated.truncate(TAG_LEN - 1);
    let cases = [
        ("a flipped bit of the tag", flipped_tag, NONCE, AAD),
        ("a flipped bit of the text", flipped_text, NONCE, AAD),
        ("another nonce", sealed.clone(), [8; NONCE_LEN], AAD),
        ("other associated data", sealed, NONCE, b"other"),
        ("less than a tag", truncated, NONCE, AAD),
    ];

    for (what, mut buffer, nonce, aad) in cases {
        let opened = Cipher::of(&dek()).open(&nonce, aad, &mut buffer);

        assert_eq!(opened, Err(Refused), "{what}");
    }
}

#[test]
fn another_key_does_not_open() {
    let mut sealed = sealed_by_ring(b"a payload");

    let opened =
        Cipher::of(&DekPlain::from_bytes([0x43; DekPlain::LEN])).open(&NONCE, AAD, &mut sealed);

    assert_eq!(opened, Err(Refused));
}

#[test]
fn the_cipher_clears_the_round_keys_it_expanded_when_it_is_dropped() {
    fn clears_on_drop<T: ZeroizeOnDrop>() {}

    clears_on_drop::<Aes256Gcm>();
}

/// The lengths of associated data that cross a block of AES: none, one block and two.
const AAD_LENGTHS: [usize; 3] = [0, 16, 32];

fn associated_data(len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| u8::try_from(index % 241).expect("below 241"))
        .collect()
}

fn sealed_by_ring_with(plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let mut in_out = plaintext.to_vec();
    ring_key()
        .seal_in_place_append_tag(
            RingNonce::assume_unique_for_key(NONCE),
            Aad::from(aad),
            &mut in_out,
        )
        .expect("ring seals");
    in_out
}

#[test]
fn what_the_cipher_seals_is_what_ring_seals_whatever_the_lengths_of_the_payload_and_of_the_associated_data()
 {
    for aad_len in AAD_LENGTHS {
        let aad = associated_data(aad_len);
        for len in LENGTHS {
            let mut sealed = plaintext(len);

            Cipher::of(&dek())
                .seal(&NONCE, &aad, &mut sealed)
                .expect("the payload seals");

            assert_eq!(
                sealed,
                sealed_by_ring_with(&plaintext(len), &aad),
                "{len} bytes under {aad_len} bytes of associated data"
            );
        }
    }
}

#[test]
fn what_ring_sealed_opens_whatever_the_lengths_of_the_payload_and_of_the_associated_data() {
    for aad_len in AAD_LENGTHS {
        let aad = associated_data(aad_len);
        for len in LENGTHS {
            let mut sealed = sealed_by_ring_with(&plaintext(len), &aad);

            Cipher::of(&dek())
                .open(&NONCE, &aad, &mut sealed)
                .expect("the payload opens");

            assert_eq!(
                sealed,
                plaintext(len),
                "{len} bytes under {aad_len} bytes of associated data"
            );
        }
    }
}
