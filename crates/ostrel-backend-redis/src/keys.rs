use std::fmt;

/// What every key and notification channel of one cluster starts with (`backend.redis.key_prefix`), so
/// clusters and other applications can share a Redis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPrefix(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeyPrefixError {
    /// Without a prefix, Ostrel's keys would mix with every other key in the database.
    #[error("the Redis key prefix must not be empty")]
    Empty,
}

impl KeyPrefix {
    pub fn new(prefix: impl Into<String>) -> Result<Self, KeyPrefixError> {
        let prefix = prefix.into();
        if prefix.is_empty() {
            return Err(KeyPrefixError::Empty);
        }
        Ok(Self(prefix))
    }
}

impl fmt::Display for KeyPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The names of the keys the adapter stores, each under the key prefix.
#[derive(Debug, Clone)]
pub(crate) struct Keys {
    prefix: KeyPrefix,
}

impl Keys {
    pub(crate) fn new(prefix: KeyPrefix) -> Self {
        Self { prefix }
    }

    /// The layout version written by `migrate`.
    pub(crate) fn layout(&self) -> String {
        self.key("meta:layout")
    }

    fn key(&self, name: &str) -> String {
        format!("{}{name}", self.prefix)
    }
}

#[cfg(test)]
#[path = "keys_test.rs"]
mod keys_test;
