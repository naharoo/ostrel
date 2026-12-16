use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::{DekPlain, MasterKeyStatus, RandomUnavailable};

pub use crate::dek::fill_from_system;

/// Fills a buffer with random bytes: the system generator in the binary, scripted bytes in tests.
pub type Fill<'a> = &'a dyn Fn(&mut [u8]) -> Result<(), RandomUnavailable>;

/// How much of the key's digest names it. Four bytes keep the name short enough to read in config and audit
/// records. Among the handful of master keys a cluster ever holds the chance that two share a name is about
/// n² / 2³³: one in eighty million for ten keys.
const NAME_DIGITS: usize = 8;

/// What a payload encryption master key's name starts with.
const NAME_PREFIX: &str = "pk-";

/// One master key as the keys document holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MasterKeyEntry {
    pub id: String,
    pub key: String,
    pub status: MasterKeyStatus,
}

impl MasterKeyEntry {
    pub fn to_json(&self) -> String {
        serde_json::json!({ "id": self.id, "key": self.key, "status": self.status }).to_string()
    }
}

/// The first `digits` lowercase hex digits of some bytes.
struct LowercaseHex<'a> {
    bytes: &'a [u8],
    digits: usize,
}

impl fmt::Display for LowercaseHex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.bytes
            .iter()
            .take(self.digits / 2)
            .try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// A master key is named after the key it holds, so that the same key never appears under two names and a
/// rotated-out key keeps the name the wrapped DEKs reference.
fn master_key_name(key: &[u8]) -> String {
    let digest = Sha256::digest(key);
    let digits = LowercaseHex {
        bytes: &digest,
        digits: NAME_DIGITS,
    };
    format!("{NAME_PREFIX}{digits}")
}

/// A freshly generated master key that wraps from now on.
pub fn generate_master_key_entry(fill: Fill<'_>) -> Result<MasterKeyEntry, RandomUnavailable> {
    let mut key = Zeroizing::new([0u8; DekPlain::LEN]);
    fill(&mut *key)?;
    Ok(MasterKeyEntry {
        id: master_key_name(&*key),
        key: BASE64.encode(*key),
        status: MasterKeyStatus::Active,
    })
}

#[cfg(test)]
#[path = "master_key_test.rs"]
mod master_key_test;
