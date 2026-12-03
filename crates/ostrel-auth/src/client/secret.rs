use std::fmt;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

use super::random::RandomSource;

/// A client secret presented at the token endpoint. Its `Debug` output is redacted.
pub struct ClientSecret(String);

/// An argon2id PHC string from the client registry. Hashes are not secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSecretHash {
    phc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientSecretHashError {
    #[error("not a complete argon2 PHC string")]
    Malformed,
    #[error("the hash uses `{algorithm}`; client secret hashes must be argon2id")]
    NotArgon2id { algorithm: String },
    #[error("an empty client secret cannot be hashed")]
    EmptySecret,
    #[error("hashing the client secret failed")]
    Hashing,
}

const ARGON2ID: &str = "argon2id";
const SALT_LENGTH: usize = 16;

impl ClientSecret {
    pub fn new(secret: String) -> Self {
        Self(secret)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl ClientSecretHash {
    /// Accepts only an argon2id hash with its parameters, salt and output.
    pub fn parse(text: &str) -> Result<Self, ClientSecretHashError> {
        let hash =
            PasswordHash::new(text).map_err(|_malformed| ClientSecretHashError::Malformed)?;
        let algorithm = hash.algorithm.as_str();
        if algorithm != ARGON2ID {
            return Err(ClientSecretHashError::NotArgon2id {
                algorithm: algorithm.to_owned(),
            });
        }
        let complete =
            hash.salt.is_some() && hash.hash.is_some() && argon2::Params::try_from(&hash).is_ok();
        if !complete {
            return Err(ClientSecretHashError::Malformed);
        }
        Ok(Self {
            phc: text.to_owned(),
        })
    }

    /// Hashes `secret` with the parameters stored in this hash and compares in constant time.
    pub fn verify(&self, secret: &ClientSecret) -> bool {
        PasswordHash::new(&self.phc).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(secret.expose().as_bytes(), &hash)
                .is_ok()
        })
    }
}

/// Hashes a client secret with argon2id's default parameters and a random salt, as `ostrel secret hash` prints it.
pub fn hash_client_secret(
    secret: &ClientSecret,
) -> Result<ClientSecretHash, ClientSecretHashError> {
    hash_client_secret_with(secret, &RandomSource::SYSTEM)
}

/// Hashes a client secret, taking the salt from `random`.
fn hash_client_secret_with(
    secret: &ClientSecret,
    random: &RandomSource<'_>,
) -> Result<ClientSecretHash, ClientSecretHashError> {
    if secret.expose().is_empty() {
        return Err(ClientSecretHashError::EmptySecret);
    }
    let mut salt = [0u8; SALT_LENGTH];
    (random.fill)(&mut salt).map_err(|_unavailable| ClientSecretHashError::Hashing)?;
    let hash = Argon2::default()
        .hash_password_with_salt(secret.expose().as_bytes(), &salt)
        .map_err(|_failed| ClientSecretHashError::Hashing)?;
    Ok(ClientSecretHash {
        phc: hash.to_string(),
    })
}

impl fmt::Display for ClientSecretHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.phc)
    }
}

impl fmt::Debug for ClientSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClientSecret(<redacted>)")
    }
}

#[cfg(test)]
#[path = "secret_test.rs"]
mod secret_test;
