//! The frames of the Gateway protocol in the JSON mapping of protobuf, which is how a scenario writes and
//! matches them, so that no language's types appear in one.

use prost::Message as _;
use prost_reflect::{
    DescriptorPool, DeserializeOptions, DynamicMessage, MessageDescriptor, SerializeOptions,
};
use serde_json::Value;

use crate::raw_forms::{self, RawFormError};

/// A frame that does not read as the message it should be.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("`{0}` is no message of the gateway protocol")]
    UnknownMessage(String),
    #[error("the bytes are no `{type_name}`: {reason}")]
    Undecodable { type_name: String, reason: String },
    #[error("the JSON is no `{type_name}`: {reason}")]
    Unwritable { type_name: String, reason: String },
    #[error("the frame is no `{type_name}`: {error}")]
    RawForm {
        type_name: String,
        error: RawFormError,
    },
}

/// The messages of the Gateway protocol, as their descriptors say.
pub struct Messages {
    pool: DescriptorPool,
}

impl Messages {
    #[expect(
        clippy::expect_used,
        reason = "the descriptor set is compiled into ostrel-gateway-proto from the gateway protos, so it always decodes"
    )]
    pub fn gateway() -> Self {
        Self {
            pool: DescriptorPool::decode(ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET)
                .expect("the descriptor set of ostrel-gateway-proto is a descriptor set"),
        }
    }

    fn descriptor(&self, type_name: &str) -> Result<MessageDescriptor, FrameError> {
        self.pool
            .get_message_by_name(type_name)
            .ok_or_else(|| FrameError::UnknownMessage(type_name.to_owned()))
    }

    /// The JSON mapping of `bytes` read as the message `type_name`: field names as the proto writes them, 64-bit
    /// integers as strings, durations as `1.5s`, bytes as base64, and every field of a message that is set or
    /// has a default, so that a pattern can name a field the sender left at it.
    pub fn to_json(&self, type_name: &str, bytes: &[u8]) -> Result<Value, FrameError> {
        let descriptor = self
            .pool
            .get_message_by_name(type_name)
            .ok_or_else(|| FrameError::UnknownMessage(type_name.to_owned()))?;
        let message =
            DynamicMessage::decode(descriptor, bytes).map_err(|error| FrameError::Undecodable {
                type_name: type_name.to_owned(),
                reason: error.to_string(),
            })?;
        let options = SerializeOptions::new()
            .stringify_64_bit_integers(true)
            .use_proto_field_name(true)
            .skip_default_fields(false);
        message
            .serialize_with_options(serde_json::value::Serializer, &options)
            .map_err(|error| FrameError::Undecodable {
                type_name: type_name.to_owned(),
                reason: error.to_string(),
            })
    }

    /// Why the raw forms in `json` are refused as part of the message `type_name`, which no unresolved capture
    /// of `json` changes.
    pub fn check_forms(&self, type_name: &str, json: &Value) -> Result<(), FrameError> {
        let descriptor = self.descriptor(type_name)?;
        raw_forms::resolve(&descriptor, json)
            .map(drop)
            .map_err(|error| FrameError::RawForm {
                type_name: type_name.to_owned(),
                error,
            })
    }

    /// The encoding of `json` as the message `type_name`.
    pub fn to_bytes(&self, type_name: &str, json: &Value) -> Result<Vec<u8>, FrameError> {
        let descriptor = self.descriptor(type_name)?;
        let resolved =
            raw_forms::resolve(&descriptor, json).map_err(|error| FrameError::RawForm {
                type_name: type_name.to_owned(),
                error,
            })?;
        let message = DynamicMessage::deserialize_with_options(
            descriptor,
            resolved,
            &DeserializeOptions::new().deny_unknown_fields(true),
        )
        .map_err(|error| FrameError::Unwritable {
            type_name: type_name.to_owned(),
            reason: error.to_string(),
        })?;
        Ok(message.encode_to_vec())
    }
}

#[cfg(test)]
#[path = "frames_test.rs"]
mod frames_test;
