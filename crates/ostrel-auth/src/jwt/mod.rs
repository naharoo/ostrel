//! JSON Web Tokens: the algorithms Ostrel accepts, JSON Web Keys, compact JWS parsing and verification, and the
//! registered claim checks.

mod algorithm;
mod claims;
mod jwk;
mod jws;

pub use algorithm::{AlgorithmError, DEFAULT_ACCEPTED_ALGORITHMS, JwsAlgorithm};
pub use claims::{ClaimError, ClaimRules};
pub use jwk::{
    JwkError, KeyAlgorithmError, KeySelectionError, KeySet, KeyType, SignatureError,
    VerificationKey,
};
pub(crate) use jwk::{decode, encode};
pub use jws::{JwsError, JwsMalformation, JwsPart, UnverifiedJws, VerifiedJws};
