//! The assertion a client signs with its own key to authenticate at the token endpoint (RFC 7523): one per
//! token request, valid for a minute, with a `jti` of its own.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, RSA_PKCS1_SHA256, RsaKeyPair,
};
use serde_json::{Map, Value, json};

use crate::config::{ClientId, Endpoint};

/// How long an assertion is valid.
const LIFETIME: Duration = Duration::from_mins(1);

/// The private key a client signs its assertions with, as the JWK it was given as. Never printed, so no value
/// formatted for a log can carry it.
#[derive(Clone)]
pub struct PrivateKey {
    jwk: String,
    key_id: Option<String>,
    signer: Arc<Signer>,
}

enum Signer {
    Ed25519(Ed25519KeyPair),
    Es256(EcdsaKeyPair),
    Rs256(RsaKeyPair),
}

/// Why a JWK is no private key the sdk can sign with. It never quotes the key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PrivateKeyError {
    #[error("it is no JSON object")]
    NotJson,
    #[error("it has no `{member}`")]
    MissingMember { member: &'static str },
    #[error("its `{member}` is no base64url text")]
    NotBase64 { member: &'static str },
    #[error("its key type `{kty}` is not one the sdk signs with; use `OKP`, `EC` or `RSA`")]
    UnsupportedKeyType { kty: String },
    #[error("its curve `{crv}` is not one the sdk signs with; use `Ed25519` or `P-256`")]
    UnsupportedCurve { crv: String },
    #[error("its members do not make a usable private key")]
    KeyRejected,
}

impl PrivateKey {
    /// The key a JWK holds: an Ed25519 (`OKP`), an ES256 (`EC`, `P-256`) or an RS256 (`RSA`) private key.
    pub fn from_jwk(text: &str) -> Result<Self, PrivateKeyError> {
        let Ok(Value::Object(jwk)) = serde_json::from_str(text) else {
            return Err(PrivateKeyError::NotJson);
        };
        let signer = match text_member(&jwk, "kty")? {
            "OKP" => ed25519(&jwk)?,
            "EC" => es256(&jwk)?,
            "RSA" => rs256(&jwk)?,
            other => {
                return Err(PrivateKeyError::UnsupportedKeyType {
                    kty: other.to_owned(),
                });
            }
        };
        let key_id = jwk.get("kid").and_then(Value::as_str).map(str::to_owned);
        Ok(Self {
            jwk: text.to_owned(),
            key_id,
            signer: Arc::new(signer),
        })
    }

    /// The same key naming itself `key_id` in the assertions it signs, instead of by the `kid` of its JWK.
    #[must_use]
    pub fn with_key_id(self, key_id: String) -> Self {
        Self {
            key_id: Some(key_id),
            ..self
        }
    }

    /// The assertion of `client` for `token_endpoint`, signed at `now`.
    pub(crate) fn assertion(
        &self,
        client: &ClientId,
        token_endpoint: &Endpoint,
        now: SystemTime,
        jti: &str,
    ) -> String {
        let mut header = Map::new();
        header.insert("alg".to_owned(), json!(self.signer.algorithm()));
        if let Some(key_id) = &self.key_id {
            header.insert("kid".to_owned(), json!(key_id));
        }
        let header = Value::Object(header);
        let expires_at = now
            .checked_add(LIFETIME)
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_secs());
        let claims = json!({
            "iss": client.as_str(),
            "sub": client.as_str(),
            "aud": token_endpoint.as_str(),
            "exp": expires_at,
            "jti": jti,
        });
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self.signer.sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

impl Signer {
    fn algorithm(&self) -> &'static str {
        match self {
            Self::Ed25519(_) => "EdDSA",
            Self::Es256(_) => "ES256",
            Self::Rs256(_) => "RS256",
        }
    }

    /// The signature over `input`. The one way signing fails is the system's source of randomness being
    /// unavailable, and then the signature is empty, which the token endpoint refuses.
    fn sign(&self, input: &[u8]) -> Vec<u8> {
        match self {
            Self::Ed25519(pair) => pair.sign(input).as_ref().to_vec(),
            Self::Es256(pair) => pair.sign(&SystemRandom::new(), input).map_or_else(
                |_unavailable| Vec::new(),
                |signature| signature.as_ref().to_vec(),
            ),
            Self::Rs256(pair) => {
                let mut signature = vec![0; pair.public().modulus_len()];
                match pair.sign(
                    &RSA_PKCS1_SHA256,
                    &SystemRandom::new(),
                    input,
                    &mut signature,
                ) {
                    Ok(()) => signature,
                    Err(_unavailable) => Vec::new(),
                }
            }
        }
    }
}

fn text_member<'a>(
    jwk: &'a Map<String, Value>,
    member: &'static str,
) -> Result<&'a str, PrivateKeyError> {
    jwk.get(member)
        .ok_or(PrivateKeyError::MissingMember { member })?
        .as_str()
        .ok_or(PrivateKeyError::NotBase64 { member })
}

fn bytes_member(
    jwk: &Map<String, Value>,
    member: &'static str,
) -> Result<Vec<u8>, PrivateKeyError> {
    URL_SAFE_NO_PAD
        .decode(text_member(jwk, member)?)
        .map_err(|_malformed| PrivateKeyError::NotBase64 { member })
}

fn curve(jwk: &Map<String, Value>, supported: &str) -> Result<(), PrivateKeyError> {
    match text_member(jwk, "crv")? {
        found if found == supported => Ok(()),
        other => Err(PrivateKeyError::UnsupportedCurve {
            crv: other.to_owned(),
        }),
    }
}

fn ed25519(jwk: &Map<String, Value>) -> Result<Signer, PrivateKeyError> {
    curve(jwk, "Ed25519")?;
    let public = bytes_member(jwk, "x")?;
    let seed = bytes_member(jwk, "d")?;
    Ed25519KeyPair::from_seed_and_public_key(&seed, &public)
        .map(Signer::Ed25519)
        .map_err(|_rejected| PrivateKeyError::KeyRejected)
}

fn es256(jwk: &Map<String, Value>) -> Result<Signer, PrivateKeyError> {
    curve(jwk, "P-256")?;
    let x = bytes_member(jwk, "x")?;
    let y = bytes_member(jwk, "y")?;
    let private = bytes_member(jwk, "d")?;
    let point = [&[UNCOMPRESSED_POINT][..], &x, &y].concat();
    EcdsaKeyPair::from_private_key_and_public_key(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        &private,
        &point,
        &SystemRandom::new(),
    )
    .map(Signer::Es256)
    .map_err(|_rejected| PrivateKeyError::KeyRejected)
}

/// The first byte of an uncompressed point of an elliptic curve.
const UNCOMPRESSED_POINT: u8 = 4;

fn rs256(jwk: &Map<String, Value>) -> Result<Signer, PrivateKeyError> {
    let version = [0u8];
    let mut integers: Vec<Vec<u8>> = vec![version.to_vec()];
    for member in ["n", "e", "d", "p", "q", "dp", "dq", "qi"] {
        integers.push(bytes_member(jwk, member)?);
    }
    let body = integers
        .iter()
        .flat_map(|integer| der_integer(integer))
        .collect::<Vec<u8>>();
    let der = der_with_length(SEQUENCE, &body);
    RsaKeyPair::from_der(&der)
        .map(Signer::Rs256)
        .map_err(|_rejected| PrivateKeyError::KeyRejected)
}

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 0x02;

/// An unsigned big-endian integer as a DER INTEGER: no leading zeros, and one in front where the top bit is set.
fn der_integer(unsigned: &[u8]) -> Vec<u8> {
    let first_significant = unsigned
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(unsigned.len().saturating_sub(1));
    let significant = unsigned.get(first_significant..).unwrap_or_default();
    let mut content = Vec::with_capacity(significant.len() + 1);
    if significant.first().is_some_and(|byte| byte & 0x80 != 0) {
        content.push(0);
    }
    content.extend_from_slice(significant);
    der_with_length(INTEGER, &content)
}

fn der_with_length(tag: u8, content: &[u8]) -> Vec<u8> {
    let length = content.len();
    let mut encoded = vec![tag];
    if length < 0x80 {
        encoded.push(u8::try_from(length).unwrap_or_default());
    } else {
        let bytes = length.to_be_bytes();
        let significant: Vec<u8> = bytes
            .iter()
            .copied()
            .skip_while(|byte| *byte == 0)
            .collect();
        encoded.push(0x80 | u8::try_from(significant.len()).unwrap_or_default());
        encoded.extend(significant);
    }
    encoded.extend_from_slice(content);
    encoded
}

impl PartialEq for PrivateKey {
    fn eq(&self, other: &Self) -> bool {
        self.jwk == other.jwk && self.key_id == other.key_id
    }
}

impl Eq for PrivateKey {}

impl fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateKey(<redacted>)")
    }
}

#[cfg(test)]
#[path = "assertion_test.rs"]
mod assertion_test;
