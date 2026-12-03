use std::collections::HashSet;
use std::fmt;

use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::jwt::{JwkError, JwsAlgorithm, KeySet, KeyType, VerificationKey, decode, encode};

/// What a signing key may do: sign (exactly one key) or only verify tokens signed before a rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningKeyStatus {
    Active,
    VerifyOnly,
}

/// The algorithms Ostrel signs access tokens with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSigningAlgorithm {
    EdDsa,
    Es256,
}

/// The signing keys from `signing_keys_env` or `signing_keys_file`: one active key that signs access tokens and the
/// verify-only keys that still validate them. Its `Debug` output names the kids only.
pub struct SigningKeySet {
    active: ActiveKey,
    verification_keys: KeySet,
    jwks: Value,
}

struct ActiveKey {
    kid: String,
    algorithm: TokenSigningAlgorithm,
    signer: Signer,
}

enum Signer {
    Ed25519(Ed25519KeyPair),
    Es256(EcdsaKeyPair),
}

/// Why the signing keys cannot be loaded. No variant carries key material.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SigningKeysError {
    #[error(
        "the signing keys are not a `{{\"keys\": [{{\"kid\", \"status\", \"jwk\"}}]}}` document (line {line}, column {column})"
    )]
    InvalidDocument { line: usize, column: usize },
    #[error("signing key {index} has an empty kid")]
    EmptyKid { index: usize },
    #[error("two signing keys have kid `{kid}`")]
    DuplicateKid { kid: String },
    #[error("signing key `{kid}` has status `{status}`; use `active` or `verify_only`")]
    UnknownStatus { kid: String, status: String },
    #[error("no signing key is `active`")]
    NoActiveKey,
    #[error("exactly one signing key may be `active`, found {kids:?}")]
    MultipleActiveKeys { kids: Vec<String> },
    #[error("signing key `{kid}` is not a valid JWK: {source}")]
    InvalidKey { kid: String, source: JwkError },
    #[error("signing key `{kid}` is a {key_type} key; signing keys are Ed25519 or P-256")]
    UnsupportedKeyType { kid: String, key_type: KeyType },
    #[error("the active signing key `{kid}` has no private member `d`")]
    MissingPrivateKey { kid: String },
    #[error(
        "the private member of signing key `{kid}` does not form a key pair with its public key"
    )]
    InvalidPrivateKey { kid: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("signing the token failed")]
pub struct SigningError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SigningKeysDocument {
    keys: Vec<SigningKeyEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SigningKeyEntry {
    kid: String,
    status: String,
    jwk: Value,
}

impl SigningKeySet {
    /// Reads the signing keys document. Every key must be Ed25519 or P-256; exactly one is `active` and holds its
    /// private member `d`.
    pub fn from_json(document: &[u8]) -> Result<Self, SigningKeysError> {
        let document: SigningKeysDocument = serde_json::from_slice(document).map_err(|error| {
            SigningKeysError::InvalidDocument {
                line: error.line(),
                column: error.column(),
            }
        })?;
        let mut kids = HashSet::new();
        let mut active = Vec::new();
        let mut verification_keys = Vec::new();
        let mut published = Vec::new();
        for (index, entry) in document.keys.iter().enumerate() {
            if entry.kid.is_empty() {
                return Err(SigningKeysError::EmptyKid { index });
            }
            if !kids.insert(entry.kid.as_str()) {
                return Err(SigningKeysError::DuplicateKid {
                    kid: entry.kid.clone(),
                });
            }
            let status = entry.status()?;
            let (key, algorithm) = entry.public_key()?;
            if status == SigningKeyStatus::Active {
                active.push(ActiveKey {
                    kid: entry.kid.clone(),
                    algorithm,
                    signer: entry.signer(algorithm, &key)?,
                });
            }
            let mut jwk = key.public_jwk();
            jwk.insert("use".to_owned(), "sig".into());
            jwk.insert("alg".to_owned(), algorithm.jws().name().into());
            published.push(Value::Object(jwk));
            verification_keys.push(key);
        }
        let active = match <[ActiveKey; 1]>::try_from(active) {
            Ok([active]) => active,
            Err(active) if active.is_empty() => return Err(SigningKeysError::NoActiveKey),
            Err(active) => {
                return Err(SigningKeysError::MultipleActiveKeys {
                    kids: active.into_iter().map(|key| key.kid).collect(),
                });
            }
        };
        Ok(Self {
            active,
            verification_keys: KeySet::new(verification_keys),
            jwks: json!({ "keys": published }),
        })
    }

    pub fn active_kid(&self) -> &str {
        &self.active.kid
    }

    pub fn active_algorithm(&self) -> TokenSigningAlgorithm {
        self.active.algorithm
    }

    /// Every key of the set, active and verify-only, as tokens are validated against them.
    pub fn verification_keys(&self) -> &KeySet {
        &self.verification_keys
    }

    /// The JWKS document published at `/.well-known/jwks.json`: the public members of every key.
    pub fn jwks(&self) -> Value {
        self.jwks.clone()
    }

    /// Signs `claims` with the active key; the header carries its `kid` and, when given, `typ`.
    pub(crate) fn sign(
        &self,
        token_type: Option<&str>,
        claims: &Map<String, Value>,
    ) -> Result<String, SigningError> {
        let mut header = json!({"alg": self.active.algorithm.jws().name(), "kid": self.active.kid});
        if let (Some(token_type), Value::Object(members)) = (token_type, &mut header) {
            members.insert("typ".to_owned(), token_type.into());
        }
        let signing_input = format!(
            "{}.{}",
            encode(header.to_string().as_bytes()),
            encode(Value::Object(claims.clone()).to_string().as_bytes())
        );
        let signature = match &self.active.signer {
            Signer::Ed25519(pair) => pair.sign(signing_input.as_bytes()).as_ref().to_vec(),
            Signer::Es256(pair) => pair
                .sign(&SystemRandom::new(), signing_input.as_bytes())
                .map_err(|_failed| SigningError)?
                .as_ref()
                .to_vec(),
        };
        Ok(format!("{signing_input}.{}", encode(&signature)))
    }
}

impl SigningKeyEntry {
    fn status(&self) -> Result<SigningKeyStatus, SigningKeysError> {
        match self.status.as_str() {
            "active" => Ok(SigningKeyStatus::Active),
            "verify_only" => Ok(SigningKeyStatus::VerifyOnly),
            other => Err(SigningKeysError::UnknownStatus {
                kid: self.kid.clone(),
                status: other.to_owned(),
            }),
        }
    }

    /// The entry's `kid` replaces any `kid` inside its JWK.
    fn public_key(&self) -> Result<(VerificationKey, TokenSigningAlgorithm), SigningKeysError> {
        let mut jwk = self.jwk.clone();
        if let Value::Object(members) = &mut jwk {
            members.insert("kid".to_owned(), self.kid.clone().into());
        }
        let key =
            VerificationKey::from_jwk(&jwk).map_err(|source| SigningKeysError::InvalidKey {
                kid: self.kid.clone(),
                source,
            })?;
        let algorithm = match key.key_type() {
            KeyType::Ed25519 => TokenSigningAlgorithm::EdDsa,
            KeyType::EcP256 => TokenSigningAlgorithm::Es256,
            key_type @ (KeyType::Rsa | KeyType::EcP384) => {
                return Err(SigningKeysError::UnsupportedKeyType {
                    kid: self.kid.clone(),
                    key_type,
                });
            }
        };
        Ok((key, algorithm))
    }

    fn signer(
        &self,
        algorithm: TokenSigningAlgorithm,
        key: &VerificationKey,
    ) -> Result<Signer, SigningKeysError> {
        let private = self
            .jwk
            .get("d")
            .ok_or_else(|| SigningKeysError::MissingPrivateKey {
                kid: self.kid.clone(),
            })?;
        let invalid = || SigningKeysError::InvalidPrivateKey {
            kid: self.kid.clone(),
        };
        let private = private
            .as_str()
            .and_then(|text| decode("d", text).ok())
            .ok_or_else(invalid)?;
        let public = key.curve_point().ok_or_else(invalid)?;
        match algorithm {
            TokenSigningAlgorithm::EdDsa => {
                Ed25519KeyPair::from_seed_and_public_key(&private, &public)
                    .map(Signer::Ed25519)
                    .map_err(|_rejected| invalid())
            }
            TokenSigningAlgorithm::Es256 => EcdsaKeyPair::from_private_key_and_public_key(
                &ECDSA_P256_SHA256_FIXED_SIGNING,
                &private,
                &public,
                &SystemRandom::new(),
            )
            .map(Signer::Es256)
            .map_err(|_rejected| invalid()),
        }
    }
}

impl TokenSigningAlgorithm {
    pub fn jws(self) -> JwsAlgorithm {
        match self {
            Self::EdDsa => JwsAlgorithm::EdDsa,
            Self::Es256 => JwsAlgorithm::Es256,
        }
    }
}

impl SigningKeyStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::VerifyOnly => "verify_only",
        }
    }
}

impl fmt::Debug for SigningKeySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kids: Vec<Option<&str>> = self.verification_keys.kids().collect();
        f.debug_struct("SigningKeySet")
            .field("active", &self.active.kid)
            .field("kids", &kids)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "signing_keys_test.rs"]
mod signing_keys_test;
