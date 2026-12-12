//! The items of a stream, judged against the policy of its op before they are appended: their size, their count
//! in a direction and, where the op validates its items, their message.

use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, RejectReason};
use ostrel_registry::schema_validation::{PayloadError, PayloadSchema};
use prost_reflect::DynamicMessage;

/// What the policy of a stream says of one direction's items, and the schema they are of.
#[derive(Debug, Clone)]
pub struct ItemRules {
    pub max_item_bytes: u64,
    /// `None`: no limit.
    pub max_items: Option<u64>,
    /// Whether the message's rules are checked beyond decoding it.
    pub validate: bool,
    pub schema: PayloadSchema,
}

impl PartialEq for ItemRules {
    /// The schemas are the same where they name the same message type, which is all a call's rules are told by.
    fn eq(&self, other: &Self) -> bool {
        self.max_item_bytes == other.max_item_bytes
            && self.max_items == other.max_items
            && self.validate == other.validate
            && self.schema.message().full_name() == other.schema.message().full_name()
    }
}

impl Eq for ItemRules {}

/// Whose items are judged, which decides the outcome a violation ends the stream with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender {
    Caller,
    Responder,
}

/// How an item broke the policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    TooLarge { size: u64, limit: u64 },
    TooMany { limit: u64 },
    Invalid { detail: String },
}

/// The items one side of a stream sent so far, judged one at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemJudge {
    rules: ItemRules,
    sender: Sender,
    taken: u64,
}

impl ItemJudge {
    /// A judge of the items `sender` sends, `taken` of which were counted already (the first item of a call is
    /// judged where the call is admitted).
    pub fn new(rules: ItemRules, sender: Sender, taken: u64) -> Self {
        Self {
            rules,
            sender,
            taken,
        }
    }

    /// Judges the next item: its size first, then its count, then its message, the cheapest check first. A
    /// judged item is counted; one that broke the policy is not.
    pub fn judge(&mut self, payload: &[u8]) -> Result<(), Violation> {
        let size = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        if size > self.rules.max_item_bytes {
            return Err(Violation::TooLarge {
                size,
                limit: self.rules.max_item_bytes,
            });
        }
        if let Some(limit) = self.rules.max_items
            && self.taken >= limit
        {
            return Err(Violation::TooMany { limit });
        }
        let message = DynamicMessage::decode(self.rules.schema.message().clone(), payload)
            .map_err(|error| Violation::Invalid {
                detail: PayloadError::Undecodable(error).to_string(),
            })?;
        if self.rules.validate {
            self.rules
                .schema
                .check(&message)
                .map_err(|error| Violation::Invalid {
                    detail: error.to_string(),
                })?;
        }
        self.taken += 1;
        Ok(())
    }

    /// The outcome a stream ends with when `violation` was found in the items of the side this judge is for.
    pub fn outcome(&self, violation: &Violation) -> Outcome {
        let (detail, detail_code, reject_reason) = match violation {
            Violation::TooLarge { size, limit } => (
                format!("an item of {size} bytes is over the limit of {limit} bytes"),
                "PAYLOAD_TOO_LARGE",
                RejectReason::PayloadTooLarge,
            ),
            Violation::TooMany { limit } => (
                format!(
                    "the {} sent more than the {limit} items the op allows",
                    match self.sender {
                        Sender::Caller => "caller",
                        Sender::Responder => "responder",
                    }
                ),
                "MAX_ITEMS",
                RejectReason::PayloadTooLarge,
            ),
            Violation::Invalid { detail } => (
                detail.clone(),
                "INVALID_RESPONSE",
                RejectReason::InvalidArgument,
            ),
        };
        match self.sender {
            Sender::Caller => Outcome {
                code: OutcomeCode::Rejected.into(),
                reject_reason: reject_reason.into(),
                detail,
                detail_code: match violation {
                    Violation::TooMany { .. } => detail_code.to_owned(),
                    Violation::TooLarge { .. } | Violation::Invalid { .. } => String::new(),
                },
                ..Outcome::default()
            },
            Sender::Responder => Outcome {
                code: OutcomeCode::ResponderFailed.into(),
                detail,
                detail_code: detail_code.to_owned(),
                ..Outcome::default()
            },
        }
    }
}

#[cfg(test)]
#[path = "stream_items_test.rs"]
mod stream_items_test;
