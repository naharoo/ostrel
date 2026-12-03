use std::fmt;

/// A breaking-change rule. Its code is an immutable identifier: never renamed, renumbered or reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BreakingRule {
    MessageDeleted,
    FieldDeleted,
    FieldNumberReused,
    FieldTypeChanged,
    FieldCardinalityChanged,
    FieldNameChanged,
    FieldOneofChanged,
    EnumDeleted,
    EnumValueDeleted,
    EnumValueChanged,
    RpcTypesChanged,
    ExchangePatternChanged,
    DispatchChanged,
    RpcDeleted,
}

impl BreakingRule {
    pub const ALL: [Self; 14] = [
        Self::MessageDeleted,
        Self::FieldDeleted,
        Self::FieldNumberReused,
        Self::FieldTypeChanged,
        Self::FieldCardinalityChanged,
        Self::FieldNameChanged,
        Self::FieldOneofChanged,
        Self::EnumDeleted,
        Self::EnumValueDeleted,
        Self::EnumValueChanged,
        Self::RpcTypesChanged,
        Self::ExchangePatternChanged,
        Self::DispatchChanged,
        Self::RpcDeleted,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::MessageDeleted => "MESSAGE_DELETED",
            Self::FieldDeleted => "FIELD_DELETED",
            Self::FieldNumberReused => "FIELD_NUMBER_REUSED",
            Self::FieldTypeChanged => "FIELD_TYPE_CHANGED",
            Self::FieldCardinalityChanged => "FIELD_CARDINALITY_CHANGED",
            Self::FieldNameChanged => "FIELD_NAME_CHANGED",
            Self::FieldOneofChanged => "FIELD_ONEOF_CHANGED",
            Self::EnumDeleted => "ENUM_DELETED",
            Self::EnumValueDeleted => "ENUM_VALUE_DELETED",
            Self::EnumValueChanged => "ENUM_VALUE_CHANGED",
            Self::RpcTypesChanged => "RPC_TYPES_CHANGED",
            Self::ExchangePatternChanged => "EXCHANGE_PATTERN_CHANGED",
            Self::DispatchChanged => "DISPATCH_CHANGED",
            Self::RpcDeleted => "RPC_DELETED",
        }
    }
}

impl fmt::Display for BreakingRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

#[cfg(test)]
#[path = "rule_test.rs"]
mod rule_test;
