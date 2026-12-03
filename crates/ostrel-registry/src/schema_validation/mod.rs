//! Schema validation of payloads: a request, response or stream item decodes against its message type of the
//! call's revision, fits its size limit and satisfies the enforced subset of the `buf.validate` (protovalidate)
//! rules on its fields. Rules outside the subset are listed, never enforced.

mod constraints;
mod rules;

#[cfg(test)]
pub(crate) mod test_support;

use std::sync::Arc;

use ostrel_config::ByteSize;
use prost_reflect::prost::DecodeError;
use prost_reflect::{DynamicMessage, MessageDescriptor, ReflectMessage as _};

pub use constraints::{ConstraintViolation, ConstraintViolations};
pub use rules::{
    IgnoredValidateRule, ValidateRuleError, ValidateRuleErrorKind, ValidateRuleErrors,
};

use rules::{MessagePlans, read_rules};

/// What a payload of one message type is validated against: the type and the enforced rules of it and of every
/// message type it reaches.
#[derive(Debug, Clone)]
pub struct PayloadSchema {
    message: MessageDescriptor,
    plans: Arc<MessagePlans>,
    ignored: Arc<[IgnoredValidateRule]>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PayloadError {
    #[error("payload is {size} bytes, over the limit of {} bytes", limit.bytes())]
    TooLarge { size: u64, limit: ByteSize },
    #[error("payload does not decode: {0}")]
    Undecodable(DecodeError),
    #[error("payload breaks its validation rules: {0}")]
    Constraints(ConstraintViolations),
    #[error("expected a {expected} message, found {found}")]
    MessageTypeMismatch { expected: String, found: String },
}

impl PayloadSchema {
    /// Reads the `buf.validate` rules of `message` and of every message type it reaches. Fails when a rule of the
    /// enforced subset cannot be enforced: a pattern that does not compile, or rules of another field type.
    pub fn new(message: MessageDescriptor) -> Result<Self, ValidateRuleErrors> {
        let read = read_rules(&message)?;
        Ok(Self {
            message,
            plans: Arc::new(read.plans),
            ignored: read.ignored.into(),
        })
    }

    pub fn message(&self) -> &MessageDescriptor {
        &self.message
    }

    /// The rules outside the enforced subset, in element path order.
    pub fn ignored_rules(&self) -> &[IgnoredValidateRule] {
        &self.ignored
    }

    /// Decodes a protobuf `payload` of at most `max_bytes` and checks its rules. Unknown fields are kept and
    /// never fail validation.
    pub fn validate(
        &self,
        payload: &[u8],
        max_bytes: ByteSize,
    ) -> Result<DynamicMessage, PayloadError> {
        let size = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        if size > max_bytes.bytes() {
            return Err(PayloadError::TooLarge {
                size,
                limit: max_bytes,
            });
        }
        let message = DynamicMessage::decode(self.message.clone(), payload)
            .map_err(PayloadError::Undecodable)?;
        self.check(&message)?;
        Ok(message)
    }

    /// Checks the rules of a payload decoded elsewhere, such as from JSON.
    pub fn check(&self, message: &DynamicMessage) -> Result<(), PayloadError> {
        let found = message.descriptor();
        if found != self.message {
            return Err(PayloadError::MessageTypeMismatch {
                expected: self.message.full_name().to_owned(),
                found: found.full_name().to_owned(),
            });
        }
        ConstraintViolations::new(constraints::violations(&self.plans, message))
            .map_or(Ok(()), |violations| {
                Err(PayloadError::Constraints(violations))
            })
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
