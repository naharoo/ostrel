use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::{BreakingRule, FieldCardinality, FieldType, OneofMembership};
use crate::contract_descriptor::ElementPath;
use crate::op_policy::NonEmpty;

/// One breaking change, at the element of the contract it concerns: the element of the new revision where
/// it still exists there, else of the old one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{} at {path}: {kind}", kind.rule())]
pub struct BreakingChange {
    pub path: ElementPath,
    pub kind: BreakingChangeKind,
}

impl BreakingChange {
    pub fn rule(&self) -> BreakingRule {
        self.kind.rule()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BreakingChangeKind {
    #[error("the message was deleted")]
    MessageDeleted,
    #[error("field {number} was deleted without reserving both its number and its name")]
    FieldDeleted { number: u32 },
    #[error("field number {number} was reserved and is used again")]
    FieldNumberReused { number: u32 },
    #[error("the field type changed from {old} to {new}")]
    FieldTypeChanged { old: FieldType, new: FieldType },
    #[error("the field cardinality changed from {old} to {new}")]
    FieldCardinalityChanged {
        old: FieldCardinality,
        new: FieldCardinality,
    },
    #[error(
        "the field was renamed from `{old_name}` (JSON `{old_json_name}`) to `{new_name}` (JSON \
         `{new_json_name}`)"
    )]
    FieldNameChanged {
        old_name: String,
        old_json_name: String,
        new_name: String,
        new_json_name: String,
    },
    #[error("the field moved from {old} to {new}")]
    FieldOneofChanged {
        old: OneofMembership,
        new: OneofMembership,
    },
    #[error("the enum was deleted")]
    EnumDeleted,
    #[error("value {number} was deleted without reserving both its number and its name")]
    EnumValueDeleted { number: i32 },
    #[error("value {number} was renamed from `{old_name}` to `{new_name}`")]
    EnumValueChanged {
        number: i32,
        old_name: String,
        new_name: String,
    },
    #[error(
        "the request and response types changed from ({old_request}, {old_response}) to \
         ({new_request}, {new_response})"
    )]
    RpcTypesChanged {
        old_request: String,
        old_response: String,
        new_request: String,
        new_response: String,
    },
    #[error(
        "the exchange pattern changed from {} to {}",
        old.as_str_name(),
        new.as_str_name()
    )]
    ExchangePatternChanged {
        old: ExchangePattern,
        new: ExchangePattern,
    },
    #[error("the dispatch changed from {} to {}", old.as_str_name(), new.as_str_name())]
    DispatchChanged { old: Dispatch, new: Dispatch },
    #[error("the op was removed while it has live registrations or non-terminal calls")]
    RpcDeleted,
}

impl BreakingChangeKind {
    pub fn rule(&self) -> BreakingRule {
        match self {
            Self::MessageDeleted => BreakingRule::MessageDeleted,
            Self::FieldDeleted { .. } => BreakingRule::FieldDeleted,
            Self::FieldNumberReused { .. } => BreakingRule::FieldNumberReused,
            Self::FieldTypeChanged { .. } => BreakingRule::FieldTypeChanged,
            Self::FieldCardinalityChanged { .. } => BreakingRule::FieldCardinalityChanged,
            Self::FieldNameChanged { .. } => BreakingRule::FieldNameChanged,
            Self::FieldOneofChanged { .. } => BreakingRule::FieldOneofChanged,
            Self::EnumDeleted => BreakingRule::EnumDeleted,
            Self::EnumValueDeleted { .. } => BreakingRule::EnumValueDeleted,
            Self::EnumValueChanged { .. } => BreakingRule::EnumValueChanged,
            Self::RpcTypesChanged { .. } => BreakingRule::RpcTypesChanged,
            Self::ExchangePatternChanged { .. } => BreakingRule::ExchangePatternChanged,
            Self::DispatchChanged { .. } => BreakingRule::DispatchChanged,
            Self::RpcDeleted => BreakingRule::RpcDeleted,
        }
    }
}

/// Every breaking change of one comparison.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("breaking changes: {changes}")]
pub struct BreakingChanges {
    changes: NonEmpty<BreakingChange>,
}

impl BreakingChanges {
    /// `None` when there is no change.
    pub(crate) fn new(changes: Vec<BreakingChange>) -> Option<Self> {
        NonEmpty::new(changes).map(|changes| Self { changes })
    }

    /// Never empty: the changes of the ops in `OpId` order, then of the reachable messages, then of the
    /// reachable enums, each in full-name order.
    pub fn as_slice(&self) -> &[BreakingChange] {
        self.changes.as_slice()
    }
}

#[cfg(test)]
#[path = "change_test.rs"]
mod change_test;
