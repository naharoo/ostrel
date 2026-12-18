//! AES-256-GCM, the one place the cipher of a key is built and run.

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce as RingNonce, UnboundKey};

use crate::DekPlain;

pub(crate) const NONCE_LEN: usize = 12;
pub(crate) const TAG_LEN: usize = 16;

pub(crate) type Nonce = [u8; NONCE_LEN];

/// The cipher refused: the payload does not authenticate for the key, the nonce and the associated data, or
/// cannot be sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused;

/// AES-256-GCM under one key.
pub(crate) struct Cipher(LessSafeKey);

impl Cipher {
    pub(crate) fn of(key: &DekPlain) -> Self {
        Self(LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, key.as_bytes()).expect("a 256-bit key"),
        ))
    }

    /// Seals `buffer` in place and appends the tag.
    pub(crate) fn seal(
        &self,
        nonce: &Nonce,
        associated_data: &[u8],
        buffer: &mut Vec<u8>,
    ) -> Result<(), Refused> {
        self.0
            .seal_in_place_append_tag(
                RingNonce::assume_unique_for_key(*nonce),
                Aad::from(associated_data),
                buffer,
            )
            .map_err(|_refused| Refused)
    }

    /// Opens `buffer` in place and drops the tag.
    pub(crate) fn open(
        &self,
        nonce: &Nonce,
        associated_data: &[u8],
        buffer: &mut Vec<u8>,
    ) -> Result<(), Refused> {
        let plaintext_len = self
            .0
            .open_in_place(
                RingNonce::assume_unique_for_key(*nonce),
                Aad::from(associated_data),
                buffer,
            )
            .map_err(|_refused| Refused)?
            .len();
        buffer.truncate(plaintext_len);
        Ok(())
    }
}

#[cfg(test)]
#[path = "aead_test.rs"]
mod aead_test;
