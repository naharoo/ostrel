use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer};

/// A glob over `OpId`s, as in `groups.overrides[].ops` and `quotas[].ops`. `*` matches any run of
/// characters, including none, `.` and `/`; every other character matches itself, case-sensitively.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OpGlob(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpGlobError {
    #[error("an op glob must not be empty")]
    Empty,
    #[error(
        "`{character}` cannot appear in an op glob; use letters, digits, `_`, `.`, `/` and `*`"
    )]
    InvalidCharacter { character: char },
    #[error("an op glob has at most one `/`, between service and method")]
    MultipleSlashes,
    #[error("`**` is not supported; a single `*` already matches across `.` and `/`")]
    AdjacentWildcards,
}

impl OpGlob {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, op_id: &str) -> bool {
        let Some((prefix, after_first_wildcard)) = self.0.split_once('*') else {
            return op_id == self.0;
        };
        let (between_wildcards, suffix) = after_first_wildcard
            .rsplit_once('*')
            .unwrap_or(("", after_first_wildcard));
        let Some(mut rest) = op_id.strip_prefix(prefix) else {
            return false;
        };
        for literal in between_wildcards.split('*') {
            match rest.split_once(literal) {
                Some((_, after)) => rest = after,
                None => return false,
            }
        }
        rest.ends_with(suffix)
    }
}

impl FromStr for OpGlob {
    type Err = OpGlobError;

    fn from_str(pattern: &str) -> Result<Self, Self::Err> {
        if pattern.is_empty() {
            return Err(OpGlobError::Empty);
        }
        if let Some(character) = pattern
            .chars()
            .find(|&character| !is_glob_character(character))
        {
            return Err(OpGlobError::InvalidCharacter { character });
        }
        if pattern.matches('/').count() > 1 {
            return Err(OpGlobError::MultipleSlashes);
        }
        if pattern.contains("**") {
            return Err(OpGlobError::AdjacentWildcards);
        }
        Ok(Self(pattern.to_owned()))
    }
}

fn is_glob_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '/' | '*')
}

impl fmt::Display for OpGlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for OpGlob {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::parsed::from_str(deserializer, "an op glob")
    }
}

impl serde::Serialize for OpGlob {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(test)]
#[path = "op_glob_test.rs"]
mod op_glob_test;
