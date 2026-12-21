use std::fmt;
use std::str::FromStr;

use sha2::{Digest as _, Sha256};

use crate::literals::ContentHashLiteral;

/// The content hash of a canonical descriptor set: `sha256:` followed by the lowercase hex SHA-256 digest of the
/// canonical bytes. Two hashes are equal exactly when their text forms are.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentHash(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ContentHashError {
    #[error("content hash must start with `{ALGORITHM_PREFIX}`")]
    MissingAlgorithmPrefix,
    #[error("content hash digest is {length} characters long, expected {DIGEST_LENGTH}")]
    WrongDigestLength { length: usize },
    #[error(
        "content hash digest may contain only lowercase hex digits, found {character:?} at character {position}"
    )]
    InvalidDigestCharacter { character: char, position: usize },
}

const ALGORITHM_PREFIX: &str = "sha256:";
const DIGEST_LENGTH: usize = 64;

impl ContentHash {
    pub(super) fn of_canonical_bytes(canonical_bytes: &[u8]) -> Self {
        let digest = Sha256::digest(canonical_bytes);
        Self(format!("{ALGORITHM_PREFIX}{}", LowercaseHex(&digest)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ContentHash {
    type Err = ContentHashError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digest = text
            .strip_prefix(ALGORITHM_PREFIX)
            .ok_or(ContentHashError::MissingAlgorithmPrefix)?;
        if let Some((position, character)) = digest
            .chars()
            .enumerate()
            .find(|&(_, character)| !is_lowercase_hex_digit(character))
        {
            return Err(ContentHashError::InvalidDigestCharacter {
                character,
                position,
            });
        }
        if digest.len() != DIGEST_LENGTH {
            return Err(ContentHashError::WrongDigestLength {
                length: digest.len(),
            });
        }
        Ok(Self(text.to_owned()))
    }
}

impl From<ContentHashLiteral<'_>> for ContentHash {
    fn from(literal: ContentHashLiteral<'_>) -> Self {
        Self(literal.text.to_owned())
    }
}

impl TryFrom<&str> for ContentHash {
    type Error = ContentHashError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

struct LowercaseHex<'a>(&'a [u8]);

impl fmt::Display for LowercaseHex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

fn is_lowercase_hex_digit(character: char) -> bool {
    matches!(character, '0'..='9' | 'a'..='f')
}

#[cfg(test)]
#[path = "content_hash_test.rs"]
mod content_hash_test;
