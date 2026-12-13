use ostrel_config::SigningAlgorithm;

use crate::untrusted::Untrusted;

/// A JWS signature algorithm Ostrel can verify. `none` and the HMAC algorithms have no variant, so no token signed
/// with them can ever be accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JwsAlgorithm {
    Rs256,
    Rs384,
    Rs512,
    Ps256,
    Ps384,
    Ps512,
    Es256,
    Es384,
    EdDsa,
}

/// The algorithms accepted from an issuer that configures none.
pub const DEFAULT_ACCEPTED_ALGORITHMS: [JwsAlgorithm; 4] = [
    JwsAlgorithm::Rs256,
    JwsAlgorithm::Ps256,
    JwsAlgorithm::Es256,
    JwsAlgorithm::EdDsa,
];

/// Why a token's or key's `alg` is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AlgorithmError {
    #[error("`alg: none` is never accepted")]
    None,
    #[error("HMAC algorithm {} is never accepted", Untrusted::new(name))]
    Hmac { name: String },
    #[error("unsupported algorithm {}", Untrusted::new(name))]
    Unsupported { name: String },
}

const ALL: [JwsAlgorithm; 9] = [
    JwsAlgorithm::Rs256,
    JwsAlgorithm::Rs384,
    JwsAlgorithm::Rs512,
    JwsAlgorithm::Ps256,
    JwsAlgorithm::Ps384,
    JwsAlgorithm::Ps512,
    JwsAlgorithm::Es256,
    JwsAlgorithm::Es384,
    JwsAlgorithm::EdDsa,
];

impl JwsAlgorithm {
    /// Reads a JOSE `alg` value. Names are case-sensitive, except that every spelling of `none` is refused as `none`.
    pub fn from_header(name: &str) -> Result<Self, AlgorithmError> {
        if name.eq_ignore_ascii_case("none") {
            return Err(AlgorithmError::None);
        }
        if name.starts_with("HS") {
            return Err(AlgorithmError::Hmac {
                name: name.to_owned(),
            });
        }
        ALL.into_iter()
            .find(|algorithm| algorithm.name() == name)
            .ok_or_else(|| AlgorithmError::Unsupported {
                name: name.to_owned(),
            })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rs256 => "RS256",
            Self::Rs384 => "RS384",
            Self::Rs512 => "RS512",
            Self::Ps256 => "PS256",
            Self::Ps384 => "PS384",
            Self::Ps512 => "PS512",
            Self::Es256 => "ES256",
            Self::Es384 => "ES384",
            Self::EdDsa => "EdDSA",
        }
    }
}

impl From<SigningAlgorithm> for JwsAlgorithm {
    fn from(configured: SigningAlgorithm) -> Self {
        match configured {
            SigningAlgorithm::Rs256 => Self::Rs256,
            SigningAlgorithm::Rs384 => Self::Rs384,
            SigningAlgorithm::Rs512 => Self::Rs512,
            SigningAlgorithm::Ps256 => Self::Ps256,
            SigningAlgorithm::Ps384 => Self::Ps384,
            SigningAlgorithm::Ps512 => Self::Ps512,
            SigningAlgorithm::Es256 => Self::Es256,
            SigningAlgorithm::Es384 => Self::Es384,
            SigningAlgorithm::EdDsa => Self::EdDsa,
        }
    }
}

#[cfg(test)]
#[path = "algorithm_test.rs"]
mod algorithm_test;
