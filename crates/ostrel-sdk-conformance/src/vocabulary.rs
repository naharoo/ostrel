//! The arguments each command of the vocabulary lists, and the refusal of any other.

use serde_json::Value;

/// The arguments of every command that lists them, by command name.
#[must_use]
pub fn arguments_of(_name: &str) -> Option<Vec<&'static str>> {
    None
}

/// Why `command` is refused, or `None` when every argument of it is one `name` lists.
#[must_use]
pub fn unknown_argument(_name: &str, _command: &Value) -> Option<String> {
    None
}

#[cfg(test)]
#[path = "vocabulary_test.rs"]
mod vocabulary_test;
