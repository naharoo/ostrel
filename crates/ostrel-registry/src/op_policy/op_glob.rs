use std::fmt;
use std::str::FromStr;

use ostrel_proto::identifiers::OpId;

/// A pattern over `OpId`s in which `*` matches any run of characters, including none, `.` and `/`. Every
/// other character matches itself, case-sensitively, and must be one an `OpId` can contain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpGlob(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpGlobError {
    #[error("op glob is empty")]
    Empty,
    #[error(
        "op glob may contain only ASCII letters, digits, `_`, `.`, `/` and the wildcard `*`, found {character:?} at byte {position}"
    )]
    InvalidCharacter { character: char, position: usize },
}

const WILDCARD: char = '*';

impl OpGlob {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, op: &OpId) -> bool {
        matches_text(&self.0, &op.to_string())
    }
}

fn matches_text(pattern: &str, text: &str) -> bool {
    let mut literals = pattern.split(WILDCARD);
    let Some(prefix) = literals.next() else {
        return pattern == text;
    };
    let Some(mut rest) = text.strip_prefix(prefix) else {
        return false;
    };
    let mut middle: Vec<&str> = literals.collect();
    let Some(suffix) = middle.pop() else {
        return rest.is_empty();
    };
    for literal in middle {
        match rest.find(literal) {
            Some(start) => rest = rest.get(start + literal.len()..).unwrap_or_default(),
            None => return false,
        }
    }
    rest.ends_with(suffix)
}

impl FromStr for OpGlob {
    type Err = OpGlobError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.is_empty() {
            return Err(OpGlobError::Empty);
        }
        if let Some((position, character)) = text
            .char_indices()
            .find(|&(_, character)| !is_glob_character(character))
        {
            return Err(OpGlobError::InvalidCharacter {
                character,
                position,
            });
        }
        Ok(Self(text.to_owned()))
    }
}

fn is_glob_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '/' | WILDCARD)
}

impl fmt::Display for OpGlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
#[path = "op_glob_test.rs"]
mod op_glob_test;
