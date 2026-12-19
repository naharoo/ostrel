//! AES-256-GCM, the one place the cipher of a key is built and run.

use aes_gcm::aead::AeadInOut;
use aes_gcm::{Aes256Gcm, KeyInit};

use crate::DekPlain;

pub(crate) const NONCE_LEN: usize = 12;
pub(crate) const TAG_LEN: usize = 16;

pub(crate) type Nonce = [u8; NONCE_LEN];

/// The cipher refused: the payload does not authenticate for the key, the nonce and the associated data, or
/// cannot be sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused;

/// AES-256-GCM under one key. Dropping it clears the round keys expanded from the key and the hash key
/// derived from it, which `ring` keeps in a schedule of its own that clears nothing: the guarantee is the
/// `zeroize` feature of `aes-gcm`, and the build fails without it.
pub(crate) struct Cipher(Aes256Gcm);

const _: () = clears_on_drop::<Aes256Gcm>();

const fn clears_on_drop<T: zeroize::ZeroizeOnDrop>() {}

impl Cipher {
    #[expect(
        clippy::expect_used,
        reason = "a DekPlain is always the 32 bytes of an AES-256 key"
    )]
    pub(crate) fn of(key: &DekPlain) -> Self {
        Self(Aes256Gcm::new_from_slice(key.as_bytes()).expect("a 256-bit key"))
    }

    /// Seals `buffer` in place and appends the tag.
    pub(crate) fn seal(
        &self,
        nonce: &Nonce,
        associated_data: &[u8],
        buffer: &mut Vec<u8>,
    ) -> Result<(), Refused> {
        self.0
            .encrypt_in_place(&(*nonce).into(), associated_data, buffer)
            .map_err(|_refused| Refused)
    }

    /// Opens `buffer` in place and drops the tag.
    pub(crate) fn open(
        &self,
        nonce: &Nonce,
        associated_data: &[u8],
        buffer: &mut Vec<u8>,
    ) -> Result<(), Refused> {
        self.0
            .decrypt_in_place(&(*nonce).into(), associated_data, buffer)
            .map_err(|_refused| Refused)
    }
}

#[cfg(test)]
#[path = "aead_test.rs"]
mod aead_test;
