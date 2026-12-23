use std::fmt;

/// The name of the schema a deployment keeps its objects in: a plain identifier, so that the SQL the adapter
/// builds around it can quote it and never escape it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaName(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "backend.postgres.schema {name:?} is not a plain identifier: it is 1 to 63 bytes, begins with a lowercase letter or an underscore, holds only lowercase letters, digits and underscores, and does not begin with pg_"
)]
pub struct SchemaNameError {
    pub name: String,
}

const LONGEST_IDENTIFIER: usize = 63;
const RESERVED_PREFIX: &str = "pg_";

impl SchemaName {
    /// # Errors
    ///
    /// When `name` is not a plain identifier.
    pub fn new(name: &str) -> Result<Self, SchemaNameError> {
        let mut bytes = name.bytes();
        let starts_plain = bytes
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first == b'_');
        let continues_plain = bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
        });
        if starts_plain
            && continues_plain
            && name.len() <= LONGEST_IDENTIFIER
            && !name.starts_with(RESERVED_PREFIX)
        {
            Ok(Self(name.to_owned()))
        } else {
            Err(SchemaNameError {
                name: name.to_owned(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name as an SQL identifier.
    pub(crate) fn quoted(&self) -> String {
        format!("\"{}\"", self.0)
    }

    /// The name as an SQL string literal.
    pub(crate) fn literal(&self) -> String {
        format!("'{}'", self.0)
    }
}

impl fmt::Display for SchemaName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
#[path = "schema_test.rs"]
mod schema_test;
