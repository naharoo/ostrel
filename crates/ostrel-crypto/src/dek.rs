use std::fmt;

use ring::rand::{SecureRandom as _, SystemRandom};
use zeroize::Zeroize;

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
pub struct DekPlain([u8; DekPlain::LEN]);

impl DekPlain {
    /// The length of an AES-256 key.
    pub const LEN: usize = 32;

    pub const fn from_bytes(bytes: [u8; Self::LEN]) -> Self {
        Self(bytes)
    }

    pub fn generate() -> Result<Self, RandomUnavailable> {
        let mut bytes = [0u8; Self::LEN];
        fill_from_system(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub const fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }
}

impl Zeroize for DekPlain {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for DekPlain {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl fmt::Debug for DekPlain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DekPlain(..)")
    }
}

#[cfg(test)]
#[path = "dek_test.rs"]
mod dek_test;
