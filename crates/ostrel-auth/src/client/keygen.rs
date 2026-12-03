use std::fmt;

use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};
use serde_json::{Map, Value, json};

use super::random::RandomSource;
use super::signing_keys::{SigningKeyStatus, TokenSigningAlgorithm};
use crate::jwt::{VerificationKey, encode};

/// A new signing key entry for the signing keys document, as `ostrel keygen --kind signing` prints it. Its kid is
/// the RFC 7638 thumbprint of the public key. Its `Debug` output shows the kid only.
pub struct GeneratedSigningKey {
    kid: String,
    entry: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeygenError {
    #[error("the system random number generator failed")]
    RandomUnavailable,
    #[error("the generated key is not in the expected PKCS#8 form")]
    UnexpectedPkcs8,
}

const ED25519_SEED_LENGTH: usize = 32;
const DER_SEQUENCE: u8 = 0x30;
const DER_INTEGER: u8 = 0x02;
const DER_OCTET_STRING: u8 = 0x04;
const DER_LONG_FORM: u8 = 0x80;
const DER_MAX_LENGTH_OCTETS: usize = 2;

pub fn generate_signing_key(
    algorithm: TokenSigningAlgorithm,
    status: SigningKeyStatus,
) -> Result<GeneratedSigningKey, KeygenError> {
    let (public, private) = match algorithm {
        TokenSigningAlgorithm::EdDsa => ed25519_key(&RandomSource::SYSTEM)?,
        TokenSigningAlgorithm::Es256 => p256_key()?,
    };
    let kid = kid_of(&public);
    let mut jwk = public;
    jwk.insert("d".to_owned(), encode(&private).into());
    Ok(GeneratedSigningKey {
        entry: json!({"kid": kid, "status": status.name(), "jwk": jwk}),
        kid,
    })
}

/// The RFC 7638 thumbprint of a public key this module built, which is a JWK it accepts by construction.
#[expect(
    clippy::expect_used,
    reason = "the public key was built here from a kty, crv and encoded coordinates from_jwk accepts"
)]
fn kid_of(public: &Map<String, Value>) -> String {
    VerificationKey::from_jwk(&Value::Object(public.clone()))
        .expect("the public key built here is a valid JWK")
        .thumbprint()
}

fn ed25519_key(random: &RandomSource<'_>) -> Result<(Map<String, Value>, Vec<u8>), KeygenError> {
    let mut seed = [0u8; ED25519_SEED_LENGTH];
    (random.fill)(&mut seed).map_err(|_unavailable| KeygenError::RandomUnavailable)?;
    let pair = Ed25519KeyPair::from_seed_unchecked(&seed)
        .map_err(|_rejected| KeygenError::UnexpectedPkcs8)?;
    let public = text_members([
        ("kty", "OKP"),
        ("crv", "Ed25519"),
        ("x", &encode(pair.public_key().as_ref())),
    ]);
    Ok((public, seed.to_vec()))
}

fn p256_key() -> Result<(Map<String, Value>, Vec<u8>), KeygenError> {
    let rng = SystemRandom::new();
    let document = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
        .map_err(|_unavailable| KeygenError::RandomUnavailable)?;
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref(), &rng)
        .map_err(|_rejected| KeygenError::UnexpectedPkcs8)?;
    let (x, y) = pair
        .public_key()
        .as_ref()
        .split_first()
        .and_then(|(_uncompressed, coordinates)| {
            coordinates.split_at_checked(coordinates.len() / 2)
        })
        .ok_or(KeygenError::UnexpectedPkcs8)?;
    let public = text_members([
        ("kty", "EC"),
        ("crv", "P-256"),
        ("x", &encode(x)),
        ("y", &encode(y)),
    ]);
    Ok((public, ec_private_scalar(document.as_ref())?.to_vec()))
}

fn text_members<const N: usize>(members: [(&str, &str); N]) -> Map<String, Value> {
    members
        .into_iter()
        .map(|(name, value)| (name.to_owned(), Value::from(value)))
        .collect()
}

/// The private scalar of a PKCS#8 `PrivateKeyInfo` wrapping an RFC 5915 `ECPrivateKey`, as ring generates it; ring
/// offers no other way to export it.
fn ec_private_scalar(document: &[u8]) -> Result<&[u8], KeygenError> {
    let (private_key_info, _) = der_element(document, DER_SEQUENCE)?;
    let (_version, rest) = der_element(private_key_info, DER_INTEGER)?;
    let (_algorithm, rest) = der_element(rest, DER_SEQUENCE)?;
    let (private_key, _) = der_element(rest, DER_OCTET_STRING)?;
    let (ec_private_key, _) = der_element(private_key, DER_SEQUENCE)?;
    let (_ec_version, rest) = der_element(ec_private_key, DER_INTEGER)?;
    let (scalar, _) = der_element(rest, DER_OCTET_STRING)?;
    Ok(scalar)
}

/// Splits one DER element with `tag` off the front of `input`: its contents and what follows it.
fn der_element(input: &[u8], tag: u8) -> Result<(&[u8], &[u8]), KeygenError> {
    let unexpected = KeygenError::UnexpectedPkcs8;
    let (&found, rest) = input.split_first().ok_or(unexpected)?;
    if found != tag {
        return Err(unexpected);
    }
    let (&first_length_octet, rest) = rest.split_first().ok_or(unexpected)?;
    let (length, rest) = if first_length_octet < DER_LONG_FORM {
        (usize::from(first_length_octet), rest)
    } else {
        let octets = usize::from(first_length_octet & !DER_LONG_FORM);
        if octets == 0 || octets > DER_MAX_LENGTH_OCTETS {
            return Err(unexpected);
        }
        let (length_octets, rest) = rest.split_at_checked(octets).ok_or(unexpected)?;
        let length = length_octets
            .iter()
            .fold(0usize, |length, octet| (length << 8) | usize::from(*octet));
        (length, rest)
    };
    rest.split_at_checked(length).ok_or(unexpected)
}

impl GeneratedSigningKey {
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The entry for the `keys` array of the signing keys document, private key included.
    pub fn to_json(&self) -> String {
        self.entry.to_string()
    }
}

impl fmt::Debug for GeneratedSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedSigningKey")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "keygen_test.rs"]
mod keygen_test;
