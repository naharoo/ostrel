use std::fmt;

use ostrel_backend::types::Channel;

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

/// The names the adapter gives keys and notification channels outside its scripts, each under the key
/// prefix. Scripts name their keys themselves, from the prefix they are built with.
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

    /// The Redis pub/sub channel a notification channel is published on.
    pub(crate) fn channel(&self, channel: &Channel) -> String {
        self.key(&channel.name())
    }

    pub(crate) fn prefix(&self) -> &KeyPrefix {
        &self.prefix
    }

    fn key(&self, name: &str) -> String {
        format!("{}{name}", self.prefix)
    }
}

#[cfg(test)]
#[path = "keys_test.rs"]
mod keys_test;
