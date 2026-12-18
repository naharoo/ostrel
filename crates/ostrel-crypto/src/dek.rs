use std::fmt;

use ring::rand::{SecureRandom as _, SystemRandom};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// The system's random number generator failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the system random number generator failed")]
pub struct RandomUnavailable;

/// Fills `buffer` with random bytes from the system generator.
pub fn fill_from_system(buffer: &mut [u8]) -> Result<(), RandomUnavailable> {
    SystemRandom::new()
        .fill(buffer)
        .map_err(|_unavailable| RandomUnavailable)
}

/// A data encryption key in the clear. It is cleared from memory when dropped and never printed.
pub struct DekPlain(Zeroizing<[u8; DekPlain::LEN]>);

impl DekPlain {
    /// The length of an AES-256 key.
    pub const LEN: usize = 32;

    pub fn from_bytes(bytes: [u8; Self::LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// The key `bytes` holds, copied once into the key and nowhere else, or `None` where `bytes` is not
    /// [`Self::LEN`] long.
    pub fn try_from_slice(bytes: &[u8]) -> Option<Self> {
        let mut key = Zeroizing::new([0u8; Self::LEN]);
        (bytes.len() == Self::LEN).then(|| {
            key.copy_from_slice(bytes);
            Self(key)
        })
    }

    pub fn generate() -> Result<Self, RandomUnavailable> {
        let mut bytes = Zeroizing::new([0u8; Self::LEN]);
        fill_from_system(bytes.as_mut())?;
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }
}

impl Zeroize for DekPlain {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for DekPlain {}

impl fmt::Debug for DekPlain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DekPlain(..)")
    }
}

#[cfg(test)]
#[path = "dek_test.rs"]
mod dek_test;
