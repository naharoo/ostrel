use std::fmt;

use serde_json::{Map, Value};

use super::algorithm::{AlgorithmError, JwsAlgorithm};
use super::jwk::{KeySelectionError, KeySet, SignatureError, decode_base64url};

/// A compact JWS whose parts are decoded but whose signature is not yet checked: only its header and issuer may be
/// read, to decide which keys verify it.
pub struct UnverifiedJws {
    algorithm_name: String,
    key_id: Option<String>,
    token_type: Option<String>,
    claims: Map<String, Value>,
    signing_input: String,
    signature: Vec<u8>,
}

/// A JWS whose signature verified under an accepted algorithm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedJws {
    pub algorithm: JwsAlgorithm,
    pub key_id: Option<String>,
    /// The header's `typ`.
    pub token_type: Option<String>,
    pub claims: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JwsPart {
    Header,
    Claims,
    Signature,
}

/// Why a token is not a well-formed compact JWS.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwsMalformation {
    #[error("a compact JWS has 3 parts, found {found}")]
    PartCount { found: usize },
    #[error("the {part:?} is not unpadded base64url")]
    InvalidBase64 { part: JwsPart },
    #[error("the {part:?} is not a JSON object")]
    InvalidJson { part: JwsPart },
    #[error("the header has no string `alg`")]
    MissingAlgorithm,
    #[error("the header member `{member}` is not a string")]
    InvalidHeaderMember { member: &'static str },
    #[error("the header lists critical extensions, none of which are understood")]
    CriticalHeader,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwsError {
    #[error("malformed token: {0}")]
    Malformed(#[from] JwsMalformation),
    #[error(transparent)]
    Algorithm(#[from] AlgorithmError),
    #[error("algorithm {} is not accepted here", algorithm.name())]
    AlgorithmNotAccepted { algorithm: JwsAlgorithm },
    #[error(transparent)]
    KeySelection(#[from] KeySelectionError),
    #[error(transparent)]
    Signature(#[from] SignatureError),
}

impl UnverifiedJws {
    /// Fails only with [`JwsError::Malformed`].
    pub fn parse(token: &str) -> Result<Self, JwsError> {
        let parts: Vec<&str> = token.split('.').collect();
        let [header, claims, signature] = parts.as_slice() else {
            return Err(JwsMalformation::PartCount { found: parts.len() }.into());
        };
        let header_members = json_object(header, JwsPart::Header)?;
        let claims_members = json_object(claims, JwsPart::Claims)?;
        let signature = decode_part(signature, JwsPart::Signature)?;
        if header_members.contains_key("crit") {
            return Err(JwsMalformation::CriticalHeader.into());
        }
        let algorithm_name = header_members
            .get("alg")
            .and_then(Value::as_str)
            .ok_or(JwsMalformation::MissingAlgorithm)?
            .to_owned();
        Ok(Self {
            algorithm_name,
            key_id: header_text(&header_members, "kid")?,
            token_type: header_text(&header_members, "typ")?,
            claims: claims_members,
            signing_input: format!("{header}.{claims}"),
            signature,
        })
    }

    pub fn algorithm_name(&self) -> &str {
        &self.algorithm_name
    }

    pub fn key_id(&self) -> Option<&str> {
        self.key_id.as_deref()
    }

    /// The unverified `iss`, to find the issuer whose keys must verify the token.
    pub fn issuer(&self) -> Option<&str> {
        self.claims.get("iss").and_then(Value::as_str)
    }

    /// The claims as the token states them, whoever signed it. Only a path that deliberately trusts no
    /// signature (the user auth of a dev node) reads them this way.
    pub fn claims_without_verification(&self) -> &Map<String, Value> {
        &self.claims
    }

    /// The token's algorithm, when it is one of `accepted`.
    pub fn algorithm(&self, accepted: &[JwsAlgorithm]) -> Result<JwsAlgorithm, JwsError> {
        let algorithm = JwsAlgorithm::from_header(&self.algorithm_name)?;
        if accepted.contains(&algorithm) {
            Ok(algorithm)
        } else {
            Err(JwsError::AlgorithmNotAccepted { algorithm })
        }
    }

    /// Checks the algorithm, selects the key by `kid` and verifies the signature.
    pub fn verify(self, accepted: &[JwsAlgorithm], keys: &KeySet) -> Result<VerifiedJws, JwsError> {
        let algorithm = self.algorithm(accepted)?;
        let key = keys.select(self.key_id(), algorithm)?;
        key.verify(algorithm, self.signing_input.as_bytes(), &self.signature)?;
        Ok(VerifiedJws {
            algorithm,
            key_id: self.key_id,
            token_type: self.token_type,
            claims: self.claims,
        })
    }
}

impl fmt::Debug for UnverifiedJws {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnverifiedJws")
            .field("alg", &self.algorithm_name)
            .field("kid", &self.key_id)
            .field("typ", &self.token_type)
            .finish_non_exhaustive()
    }
}

fn decode_part(text: &str, part: JwsPart) -> Result<Vec<u8>, JwsMalformation> {
    decode_base64url(text).map_err(|_invalid| JwsMalformation::InvalidBase64 { part })
}

fn json_object(text: &str, part: JwsPart) -> Result<Map<String, Value>, JwsMalformation> {
    let bytes = decode_part(text, part)?;
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(members)) => Ok(members),
        Ok(_) | Err(_) => Err(JwsMalformation::InvalidJson { part }),
    }
}

fn header_text(
    header: &Map<String, Value>,
    member: &'static str,
) -> Result<Option<String>, JwsMalformation> {
    header
        .get(member)
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(JwsMalformation::InvalidHeaderMember { member })
        })
        .transpose()
}

#[cfg(test)]
#[path = "jws_test.rs"]
mod jws_test;
