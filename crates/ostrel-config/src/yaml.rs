use std::fmt;

use serde::de::DeserializeOwned;
use serde_saphyr::{DefaultMessageFormatter, DuplicateKeyPolicy, MessageFormatter};

/// A 1-based position in a YAML document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub line: u64,
    pub column: u64,
}

/// Why a YAML document did not match the config schema, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    message: String,
    location: Option<Location>,
}

impl ParseError {
    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn location(&self) -> Option<Location> {
        self.location
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.location {
            Some(Location { line, column }) => {
                write!(f, "line {line}, column {column}: {}", self.message)
            }
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ParseError {}

impl From<serde_saphyr::Error> for ParseError {
    fn from(error: serde_saphyr::Error) -> Self {
        let error = error.without_snippet();
        let message = DefaultMessageFormatter
            .format_message(error)
            .chars()
            .map(printable)
            .collect();
        let location = error.location().map(|location| Location {
            line: location.line(),
            column: location.column(),
        });
        Self { message, location }
    }
}

fn printable(character: char) -> char {
    if character.is_control() {
        ' '
    } else {
        character
    }
}

/// Parses one YAML document strictly: YAML 1.2 booleans only, no duplicate keys, no application tags,
/// and errors that never quote the offending source line (it may hold a secret).
pub(crate) fn from_yaml_str<T: DeserializeOwned>(yaml: &str) -> Result<T, ParseError> {
    let options = serde_saphyr::options! {
        strict_booleans: true,
        duplicate_keys: DuplicateKeyPolicy::Error,
        reject_unsupported_tags: true,
        with_snippet: false,
    };
    serde_saphyr::from_str_with_options(yaml, options).map_err(ParseError::from)
}

#[cfg(test)]
#[path = "yaml_test.rs"]
mod yaml_test;
