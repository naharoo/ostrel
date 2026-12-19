//! The frames of the Gateway protocol in the JSON mapping of protobuf, which is how a scenario writes and
//! matches them, so that no language's types appear in one.

use prost_reflect::DescriptorPool;
use serde_json::Value;

/// A frame that does not read as the message it should be.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("`{0}` is no message of the gateway protocol")]
    UnknownMessage(String),
    #[error("the bytes are no `{type_name}`: {reason}")]
    Undecodable { type_name: String, reason: String },
    #[error("the JSON is no `{type_name}`: {reason}")]
    Unwritable { type_name: String, reason: String },
}

/// The messages of the Gateway protocol, as their descriptors say.
pub struct Messages {
    pool: DescriptorPool,
}

impl Messages {
    pub fn gateway() -> Self {
        Self {
            pool: DescriptorPool::new(),
        }
    }

    /// The JSON mapping of `bytes` read as the message `type_name`: field names as the proto writes them, 64-bit
    /// integers as strings, durations as `1.5s`, bytes as base64, and every field of a message that is set or
    /// has a default, so that a pattern can name a field the sender left at it.
    pub fn to_json(&self, type_name: &str, bytes: &[u8]) -> Result<Value, FrameError> {
        let _ = (&self.pool, type_name, bytes);
        Err(FrameError::UnknownMessage(String::new()))
    }

    /// The encoding of `json` as the message `type_name`.
    pub fn to_bytes(&self, type_name: &str, json: &Value) -> Result<Vec<u8>, FrameError> {
        let _ = (&self.pool, type_name, json);
        Err(FrameError::UnknownMessage(String::new()))
    }
}

#[cfg(test)]
#[path = "frames_test.rs"]
mod frames_test;
