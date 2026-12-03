use std::fmt;

/// A semantic rule, named by its rule code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SemanticRule {
    AloRequiresUnary,
    AloRequiresIdempotency,
    IdempotencyRequiresUnary,
    IdempotencyField,
    DedupWindowLtTimeout,
    BroadcastRequiresUnary,
    GroupSelectionUnicastOnly,
    PreferredNeedsGroups,
    TargetOnlyTargeted,
    CollectBroadcastOnly,
    QuorumValue,
    RetrySafety,
    RetryStreams,
    RetryValues,
    AttemptTimeout,
    WaitLtTimeout,
    ProgressInterval,
    ScopeIdentityOnly,
    StreamOptionsStreamingOnly,
    StreamAlo,
    ErrorsResolve,
    QuotaDefinition,
    RedeliveriesAloOnly,
    TokenForward,
}

/// Whether breaking a rule rejects the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The contract is rejected, and an op already registered is marked INVALID.
    Error,
    /// The contract is accepted; the setting the warning names is ignored.
    Warning,
}

impl SemanticRule {
    pub const ALL: [Self; 24] = [
        Self::AloRequiresUnary,
        Self::AloRequiresIdempotency,
        Self::IdempotencyRequiresUnary,
        Self::IdempotencyField,
        Self::DedupWindowLtTimeout,
        Self::BroadcastRequiresUnary,
        Self::GroupSelectionUnicastOnly,
        Self::PreferredNeedsGroups,
        Self::TargetOnlyTargeted,
        Self::CollectBroadcastOnly,
        Self::QuorumValue,
        Self::RetrySafety,
        Self::RetryStreams,
        Self::RetryValues,
        Self::AttemptTimeout,
        Self::WaitLtTimeout,
        Self::ProgressInterval,
        Self::ScopeIdentityOnly,
        Self::StreamOptionsStreamingOnly,
        Self::StreamAlo,
        Self::ErrorsResolve,
        Self::QuotaDefinition,
        Self::RedeliveriesAloOnly,
        Self::TokenForward,
    ];

    pub fn code(self) -> &'static str {
        ""
    }

    pub fn severity(self) -> Severity {
        Severity::Error
    }
}

impl fmt::Display for SemanticRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

#[cfg(test)]
#[path = "rule_test.rs"]
mod rule_test;
