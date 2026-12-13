use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey, VerificationAlgorithm};
use serde_json::{Map, Value};

use super::algorithm::{AlgorithmError, JwsAlgorithm};
use crate::untrusted::Untrusted;

/// The kind of public key a JWK holds, which fixes the algorithms it may verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyType {
    Rsa,
    EcP256,
    EcP384,
    Ed25519,
}

/// Why a JWK or a JWKS document cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwkError {
    #[error("the JWK is not a JSON object")]
    NotAnObject,
    #[error("the document is not a JWKS: it needs a `keys` array")]
    NotAJwksDocument,
    #[error("the JWK has no `{member}`")]
    MissingMember { member: &'static str },
    #[error("the JWK member `{member}` has the wrong JSON type")]
    InvalidMember { member: &'static str },
    #[error("the JWK member `{member}` is not unpadded base64url")]
    InvalidBase64 { member: &'static str },
    #[error("the JWK member `{member}` has the wrong length for its curve")]
    InvalidKeyLength { member: &'static str },
    #[error("unsupported key type `{kty}`")]
    UnsupportedKeyType { kty: String },
    #[error("unsupported curve `{crv}`")]
    UnsupportedCurve { crv: String },
    #[error("the key is for `{value}`, not for signatures")]
    UnsupportedUse { value: String },
    #[error("the key declares an algorithm that is not accepted: {0}")]
    DeclaredAlgorithm(AlgorithmError),
}

/// Why a key may not verify a signature made with an algorithm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyAlgorithmError {
    #[error("a {key_type} key cannot verify {}", algorithm.name())]
    KeyTypeMismatch {
        algorithm: JwsAlgorithm,
        key_type: KeyType,
    },
    #[error("the key is declared for {}, not {}", declared.name(), algorithm.name())]
    DeclaredAlgorithmMismatch {
        declared: JwsAlgorithm,
        algorithm: JwsAlgorithm,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error(transparent)]
    Key(#[from] KeyAlgorithmError),
    #[error("the signature does not verify")]
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeySelectionError {
    #[error("no key with kid {:?}", kid.as_deref().map(Untrusted::new))]
    UnknownKey { kid: Option<String> },
    #[error("more than one key fits kid {:?}", kid.as_deref().map(Untrusted::new))]
    AmbiguousKey { kid: Option<String> },
    #[error(transparent)]
    Key(#[from] KeyAlgorithmError),
}

/// A public key from a JWK, able to verify the signatures of the algorithms its type allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationKey {
    kid: Option<String>,
    declared: Option<JwsAlgorithm>,
    material: PublicMaterial,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PublicMaterial {
    Rsa {
        n: Vec<u8>,
        e: Vec<u8>,
    },
    Ec {
        curve: EcCurve,
        x: Vec<u8>,
        y: Vec<u8>,
    },
    Ed25519 {
        x: Vec<u8>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EcCurve {
    P256,
    P384,
}

impl EcCurve {
    fn name(self) -> &'static str {
        match self {
            Self::P256 => "P-256",
            Self::P384 => "P-384",
        }
    }

    fn key_type(self) -> KeyType {
        match self {
            Self::P256 => KeyType::EcP256,
            Self::P384 => KeyType::EcP384,
        }
    }

    fn coordinate_length(self) -> usize {
        match self {
            Self::P256 => P256_COORDINATE_LENGTH,
            Self::P384 => P384_COORDINATE_LENGTH,
        }
    }
}

const P256_COORDINATE_LENGTH: usize = 32;
const P384_COORDINATE_LENGTH: usize = 48;
const ED25519_KEY_LENGTH: usize = 32;
const UNCOMPRESSED_POINT: u8 = 0x04;

impl VerificationKey {
    /// Reads the public members of a JWK; private members are ignored.
    pub fn from_jwk(jwk: &Value) -> Result<Self, JwkError> {
        let members = jwk.as_object().ok_or(JwkError::NotAnObject)?;
        let kty = required_text(members, "kty")?;
        let kid = optional_text(members, "kid")?.map(str::to_owned);
        if let Some(intended_use) = optional_text(members, "use")?
            && intended_use != "sig"
        {
            return Err(JwkError::UnsupportedUse {
                value: intended_use.to_owned(),
            });
        }
        let declared = optional_text(members, "alg")?
            .map(JwsAlgorithm::from_header)
            .transpose()
            .map_err(JwkError::DeclaredAlgorithm)?;
        let material = PublicMaterial::from_members(kty, members)?;
        Ok(Self {
            kid,
            declared,
            material,
        })
    }

    pub fn kid(&self) -> Option<&str> {
        self.kid.as_deref()
    }

    pub fn key_type(&self) -> KeyType {
        match &self.material {
            PublicMaterial::Rsa { .. } => KeyType::Rsa,
            PublicMaterial::Ec { curve, .. } => curve.key_type(),
            PublicMaterial::Ed25519 { .. } => KeyType::Ed25519,
        }
    }

    /// Whether this key may verify `algorithm`: its type must fit, and a declared `alg` must be the same.
    pub fn accepts(&self, algorithm: JwsAlgorithm) -> Result<(), KeyAlgorithmError> {
        let key_type = self.key_type();
        if !key_type.verifies(algorithm) {
            return Err(KeyAlgorithmError::KeyTypeMismatch {
                algorithm,
                key_type,
            });
        }
        match self.declared {
            Some(declared) if declared != algorithm => {
                Err(KeyAlgorithmError::DeclaredAlgorithmMismatch {
                    declared,
                    algorithm,
                })
            }
            Some(_) | None => Ok(()),
        }
    }

    pub fn verify(
        &self,
        algorithm: JwsAlgorithm,
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), SignatureError> {
        self.accepts(algorithm)?;
        let checked = match &self.material {
            PublicMaterial::Rsa { n, e } => rsa_parameters(algorithm).map(|parameters| {
                RsaPublicKeyComponents { n, e }.verify(parameters, message, signature)
            }),
            PublicMaterial::Ec { curve, .. } => ecdsa_algorithm(curve.key_type(), algorithm)
                .zip(self.curve_point())
                .map(|(ecdsa, point)| {
                    UnparsedPublicKey::new(ecdsa, point).verify(message, signature)
                }),
            PublicMaterial::Ed25519 { x } => (algorithm == JwsAlgorithm::EdDsa)
                .then(|| UnparsedPublicKey::new(&signature::ED25519, x).verify(message, signature)),
        };
        match checked {
            Some(Ok(())) => Ok(()),
            Some(Err(_)) | None => Err(SignatureError::Invalid),
        }
    }

    /// The raw public key of an elliptic-curve key, as ring reads it: the uncompressed point for ECDSA, the 32 bytes
    /// for Ed25519. RSA keys have none.
    pub(crate) fn curve_point(&self) -> Option<Vec<u8>> {
        match &self.material {
            PublicMaterial::Rsa { .. } => None,
            PublicMaterial::Ec { x, y, .. } => Some([&[UNCOMPRESSED_POINT][..], x, y].concat()),
            PublicMaterial::Ed25519 { x } => Some(x.clone()),
        }
    }

    /// The JWK members of the public key alone, with its `kid`: what may be published.
    pub fn public_jwk(&self) -> Map<String, Value> {
        let mut members = Map::new();
        match &self.material {
            PublicMaterial::Rsa { n, e } => {
                members.insert("kty".to_owned(), "RSA".into());
                members.insert("n".to_owned(), encode(n).into());
                members.insert("e".to_owned(), encode(e).into());
            }
            PublicMaterial::Ec { curve, x, y } => {
                members.insert("kty".to_owned(), "EC".into());
                members.insert("crv".to_owned(), curve.name().into());
                members.insert("x".to_owned(), encode(x).into());
                members.insert("y".to_owned(), encode(y).into());
            }
            PublicMaterial::Ed25519 { x } => {
                members.insert("kty".to_owned(), "OKP".into());
                members.insert("crv".to_owned(), "Ed25519".into());
                members.insert("x".to_owned(), encode(x).into());
            }
        }
        if let Some(kid) = &self.kid {
            members.insert("kid".to_owned(), kid.clone().into());
        }
        members
    }

    /// The RFC 7638 JWK thumbprint: base64url SHA-256 of the required public members in lexical order.
    pub fn thumbprint(&self) -> String {
        let canonical = match &self.material {
            PublicMaterial::Rsa { n, e } => {
                format!(r#"{{"e":"{}","kty":"RSA","n":"{}"}}"#, encode(e), encode(n))
            }
            PublicMaterial::Ec { curve, x, y } => format!(
                r#"{{"crv":"{}","kty":"EC","x":"{}","y":"{}"}}"#,
                curve.name(),
                encode(x),
                encode(y)
            ),
            PublicMaterial::Ed25519 { x } => {
                format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{}"}}"#, encode(x))
            }
        };
        encode(ring::digest::digest(&ring::digest::SHA256, canonical.as_bytes()).as_ref())
    }
}

impl PublicMaterial {
    fn from_members(kty: &str, members: &Map<String, Value>) -> Result<Self, JwkError> {
        match kty {
            "RSA" => {
                let n = required_text(members, "n")?;
                let e = required_text(members, "e")?;
                Ok(Self::Rsa {
                    n: decode("n", n)?,
                    e: decode("e", e)?,
                })
            }
            "EC" => {
                let crv = required_text(members, "crv")?;
                let curve = match crv {
                    "P-256" => EcCurve::P256,
                    "P-384" => EcCurve::P384,
                    other => {
                        return Err(JwkError::UnsupportedCurve {
                            crv: other.to_owned(),
                        });
                    }
                };
                let x = required_text(members, "x")?;
                let y = required_text(members, "y")?;
                Ok(Self::Ec {
                    curve,
                    x: decode_exact("x", x, curve.coordinate_length())?,
                    y: decode_exact("y", y, curve.coordinate_length())?,
                })
            }
            "OKP" => {
                let crv = required_text(members, "crv")?;
                if crv != "Ed25519" {
                    return Err(JwkError::UnsupportedCurve {
                        crv: crv.to_owned(),
                    });
                }
                let x = required_text(members, "x")?;
                Ok(Self::Ed25519 {
                    x: decode_exact("x", x, ED25519_KEY_LENGTH)?,
                })
            }
            other => Err(JwkError::UnsupportedKeyType {
                kty: other.to_owned(),
            }),
        }
    }
}

fn rsa_parameters(algorithm: JwsAlgorithm) -> Option<&'static signature::RsaParameters> {
    match algorithm {
        JwsAlgorithm::Rs256 => Some(&signature::RSA_PKCS1_2048_8192_SHA256),
        JwsAlgorithm::Rs384 => Some(&signature::RSA_PKCS1_2048_8192_SHA384),
        JwsAlgorithm::Rs512 => Some(&signature::RSA_PKCS1_2048_8192_SHA512),
        JwsAlgorithm::Ps256 => Some(&signature::RSA_PSS_2048_8192_SHA256),
        JwsAlgorithm::Ps384 => Some(&signature::RSA_PSS_2048_8192_SHA384),
        JwsAlgorithm::Ps512 => Some(&signature::RSA_PSS_2048_8192_SHA512),
        JwsAlgorithm::Es256 | JwsAlgorithm::Es384 | JwsAlgorithm::EdDsa => None,
    }
}

fn ecdsa_algorithm(
    key_type: KeyType,
    algorithm: JwsAlgorithm,
) -> Option<&'static dyn VerificationAlgorithm> {
    match (key_type, algorithm) {
        (KeyType::EcP256, JwsAlgorithm::Es256) => Some(&signature::ECDSA_P256_SHA256_FIXED),
        (KeyType::EcP384, JwsAlgorithm::Es384) => Some(&signature::ECDSA_P384_SHA384_FIXED),
        (KeyType::Rsa | KeyType::EcP256 | KeyType::EcP384 | KeyType::Ed25519, _) => None,
    }
}

impl KeyType {
    fn verifies(self, algorithm: JwsAlgorithm) -> bool {
        match self {
            Self::Rsa => rsa_parameters(algorithm).is_some(),
            Self::EcP256 | Self::EcP384 => ecdsa_algorithm(self, algorithm).is_some(),
            Self::Ed25519 => algorithm == JwsAlgorithm::EdDsa,
        }
    }
}

impl fmt::Display for KeyType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Rsa => "RSA",
            Self::EcP256 => "EC P-256",
            Self::EcP384 => "EC P-384",
            Self::Ed25519 => "OKP Ed25519",
        })
    }
}

fn required_text<'a>(
    members: &'a Map<String, Value>,
    member: &'static str,
) -> Result<&'a str, JwkError> {
    optional_text(members, member)?.ok_or(JwkError::MissingMember { member })
}

fn optional_text<'a>(
    members: &'a Map<String, Value>,
    member: &'static str,
) -> Result<Option<&'a str>, JwkError> {
    members
        .get(member)
        .map(|value| value.as_str().ok_or(JwkError::InvalidMember { member }))
        .transpose()
}

pub(crate) fn decode_base64url(text: &str) -> Result<Vec<u8>, base64::DecodeError> {
    URL_SAFE_NO_PAD.decode(text)
}

pub(crate) fn decode(member: &'static str, text: &str) -> Result<Vec<u8>, JwkError> {
    decode_base64url(text).map_err(|_invalid| JwkError::InvalidBase64 { member })
}

fn decode_exact(member: &'static str, text: &str, length: usize) -> Result<Vec<u8>, JwkError> {
    let bytes = decode(member, text)?;
    if bytes.len() == length {
        Ok(bytes)
    } else {
        Err(JwkError::InvalidKeyLength { member })
    }
}

pub(crate) fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Verification keys by `kid`, as an issuer publishes them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeySet {
    keys: Vec<VerificationKey>,
}

impl KeySet {
    pub fn new(keys: Vec<VerificationKey>) -> Self {
        Self { keys }
    }

    /// Reads a JWKS document. Keys Ostrel cannot verify with (other key types or curves, encryption keys, keys
    /// declared for other algorithms) are left out; a malformed key of a supported type fails the whole document.
    pub fn from_jwks_document(document: &[u8]) -> Result<Self, JwkError> {
        let parsed: Value =
            serde_json::from_slice(document).map_err(|_invalid| JwkError::NotAJwksDocument)?;
        let entries = parsed
            .get("keys")
            .and_then(Value::as_array)
            .ok_or(JwkError::NotAJwksDocument)?;
        let mut keys = Vec::with_capacity(entries.len());
        for entry in entries {
            match VerificationKey::from_jwk(entry) {
                Ok(key) => keys.push(key),
                Err(error) if error.is_unsupported_key() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Self { keys })
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn kids(&self) -> impl Iterator<Item = Option<&str>> {
        self.keys.iter().map(VerificationKey::kid)
    }

    /// Without a `kid`, whether the set has any key.
    pub fn contains_kid(&self, kid: Option<&str>) -> bool {
        match kid {
            Some(kid) => self.keys.iter().any(|key| key.kid() == Some(kid)),
            None => !self.keys.is_empty(),
        }
    }

    /// The one key that has `kid` (any key, without one) and may verify `algorithm`.
    pub fn select(
        &self,
        kid: Option<&str>,
        algorithm: JwsAlgorithm,
    ) -> Result<&VerificationKey, KeySelectionError> {
        let candidates: Vec<&VerificationKey> = self
            .keys
            .iter()
            .filter(|key| kid.is_none() || key.kid() == kid)
            .collect();
        let owned_kid = || kid.map(str::to_owned);
        let Some(first) = candidates.first() else {
            return Err(KeySelectionError::UnknownKey { kid: owned_kid() });
        };
        let mut compatible = candidates
            .iter()
            .filter(|key| key.accepts(algorithm).is_ok());
        match (compatible.next(), compatible.next()) {
            (Some(key), None) => Ok(key),
            (Some(_), Some(_)) => Err(KeySelectionError::AmbiguousKey { kid: owned_kid() }),
            (None, _) => Err(first.accepts(algorithm).err().map_or(
                KeySelectionError::UnknownKey { kid: owned_kid() },
                KeySelectionError::Key,
            )),
        }
    }
}

impl JwkError {
    fn is_unsupported_key(&self) -> bool {
        match self {
            Self::UnsupportedKeyType { .. }
            | Self::UnsupportedCurve { .. }
            | Self::UnsupportedUse { .. }
            | Self::DeclaredAlgorithm(_) => true,
            Self::NotAnObject
            | Self::NotAJwksDocument
            | Self::MissingMember { .. }
            | Self::InvalidMember { .. }
            | Self::InvalidBase64 { .. }
            | Self::InvalidKeyLength { .. } => false,
        }
    }
}

#[cfg(test)]
#[path = "jwk_test.rs"]
mod jwk_test;
