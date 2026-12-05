//! What `ostrel secret hash` prints: the argon2id hash of the client secret it read from stdin.

use std::io::Read;

use ostrel_auth::client::{ClientSecret, ClientSecretHashError, hash_client_secret};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SecretReadError {
    #[error("the secret read from stdin cannot be read")]
    Unreadable,
    #[error("the secret read from stdin is not utf-8 text")]
    NotText,
    #[error("the secret read from stdin is empty")]
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretHashError {
    #[error(transparent)]
    Read(#[from] SecretReadError),
    #[error("the secret cannot be hashed: {0}")]
    Hash(#[from] ClientSecretHashError),
}

/// The secret `input` holds: everything it carries but the line ending a shell adds, which is why a secret
/// with spaces or inner newlines in it still hashes to what the Client presents at the token endpoint.
fn secret_from(input: &mut dyn Read) -> Result<String, SecretReadError> {
    let mut read = Vec::new();
    input
        .read_to_end(&mut read)
        .map_err(|_unreadable| SecretReadError::Unreadable)?;
    let mut secret = String::from_utf8(read).map_err(|_binary| SecretReadError::NotText)?;
    if secret.ends_with("\r\n") {
        secret.truncate(secret.len() - 2);
    } else if secret.ends_with('\n') {
        secret.truncate(secret.len() - 1);
    }
    if secret.is_empty() {
        return Err(SecretReadError::Empty);
    }
    Ok(secret)
}

/// The argon2id PHC string of the secret `input` holds, for the client registry's `hash` key.
pub fn hash_from(input: &mut dyn Read) -> Result<String, SecretHashError> {
    let secret = ClientSecret::new(secret_from(input)?);
    Ok(hash_client_secret(&secret)?.to_string())
}

#[cfg(test)]
#[path = "secret_hash_test.rs"]
mod secret_hash_test;
