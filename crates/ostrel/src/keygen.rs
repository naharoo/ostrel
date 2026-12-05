//! What `ostrel keygen` generates: a signing key for access tokens, or a master key for payload encryption.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ostrel_auth::client::{
    KeygenError, SigningKeyStatus, TokenSigningAlgorithm, generate_signing_key,
};
use ring::rand::{SecureRandom as _, SystemRandom};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::cli::KeyKind;

/// The signing algorithm of a key generated without `--alg`.
const DEFAULT_SIGNING_ALGORITHM: TokenSigningAlgorithm = TokenSigningAlgorithm::EdDsa;

/// The length of a payload encryption master key, which wraps DEKs with AES-256-GCM.
const MASTER_KEY_BYTES: usize = 32;

/// How much of the key's digest names it. Four bytes keep the name short enough to read in config and audit
/// records. Among the handful of master keys a cluster ever holds the chance that two share a name is about
/// n² / 2³³: one in eighty million for ten keys.
const MASTER_KEY_NAME_DIGITS: usize = 8;

/// What a payload encryption master key's name starts with.
const MASTER_KEY_NAME_PREFIX: &str = "pk-";

/// The status of the one key `keygen` generates: the key that encrypts and signs from now on.
const ACTIVE: &str = "active";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the system random number generator failed")]
pub struct RandomUnavailable;

/// Fills a buffer with random bytes: the system generator in the binary, scripted bytes in tests.
type Fill<'a> = &'a dyn Fn(&mut [u8]) -> Result<(), RandomUnavailable>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeygenRefused {
    #[error("--alg names the algorithm of a signing key; a payload key has none")]
    AlgorithmWithoutSigningKey,
    #[error(transparent)]
    Random(#[from] RandomUnavailable),
    #[error("the signing key cannot be generated: {0}")]
    Signing(#[from] KeygenError),
}

/// The keys document the generated key is printed as, so that the output of `keygen` can be used as the
/// secret the config key reads. One key is generated, and rotation adds the next one to the array by hand.
pub fn document_of_one_key(entry: &str) -> String {
    format!(r#"{{"keys":[{entry}]}}"#)
}

fn from_system(buffer: &mut [u8]) -> Result<(), RandomUnavailable> {
    SystemRandom::new()
        .fill(buffer)
        .map_err(|_unavailable| RandomUnavailable)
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
        digits: MASTER_KEY_NAME_DIGITS,
    };
    format!("{MASTER_KEY_NAME_PREFIX}{digits}")
}

/// The entry of a freshly generated payload encryption master key.
fn payload_key_entry(fill: Fill<'_>) -> Result<Value, KeygenRefused> {
    let mut key = [0u8; MASTER_KEY_BYTES];
    fill(&mut key)?;
    Ok(json!({
        "id": master_key_name(&key),
        "status": ACTIVE,
        "key": BASE64.encode(key),
    }))
}

pub fn keys_document(
    kind: KeyKind,
    algorithm: Option<TokenSigningAlgorithm>,
) -> Result<String, KeygenRefused> {
    match (kind, algorithm) {
        (KeyKind::Signing, algorithm) => {
            let key = generate_signing_key(
                algorithm.unwrap_or(DEFAULT_SIGNING_ALGORITHM),
                SigningKeyStatus::Active,
            )?;
            Ok(document_of_one_key(&key.to_json()))
        }
        (KeyKind::Payload, None) => Ok(document_of_one_key(
            &payload_key_entry(&from_system)?.to_string(),
        )),
        (KeyKind::Payload, Some(_)) => Err(KeygenRefused::AlgorithmWithoutSigningKey),
    }
}

#[cfg(test)]
#[path = "keygen_test.rs"]
mod keygen_test;
