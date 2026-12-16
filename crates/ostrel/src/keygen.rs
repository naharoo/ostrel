//! What `ostrel keygen` generates: a signing key for access tokens, or a master key for payload encryption, which
//! `ostrel-crypto` makes.

use ostrel_auth::client::{
    KeygenError, SigningKeyStatus, TokenSigningAlgorithm, generate_signing_key,
};
use ostrel_crypto::{fill_from_system, generate_master_key_entry};

use crate::cli::KeyKind;

/// The signing algorithm of a key generated without `--alg`.
const DEFAULT_SIGNING_ALGORITHM: TokenSigningAlgorithm = TokenSigningAlgorithm::EdDsa;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeygenRefused {
    #[error("--alg names the algorithm of a signing key; a payload key has none")]
    AlgorithmWithoutSigningKey,
    #[error(transparent)]
    Random(#[from] ostrel_crypto::RandomUnavailable),
    #[error("the signing key cannot be generated: {0}")]
    Signing(#[from] KeygenError),
}

/// The keys document the generated key is printed as, so that the output of `keygen` can be used as the
/// secret the config key reads. One key is generated, and rotation adds the next one to the array by hand.
pub fn document_of_one_key(entry: &str) -> String {
    format!(r#"{{"keys":[{entry}]}}"#)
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
            &generate_master_key_entry(&fill_from_system)?.to_json(),
        )),
        (KeyKind::Payload, Some(_)) => Err(KeygenRefused::AlgorithmWithoutSigningKey),
    }
}

#[cfg(test)]
#[path = "keygen_test.rs"]
mod keygen_test;
