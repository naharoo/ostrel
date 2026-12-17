use std::fmt;

/// A semantic rule, named by its rule code. Ordered as [`SemanticRule::ALL`], the order violations are reported in.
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
    InstancePreferenceUnicastOnly,
    InstancePreferenceWait,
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
    StreamWindowItems,
    StreamWindowBytes,
    ErrorsResolve,
    QuotaDefinition,
    RedeliveriesAloOnly,
    TokenForward,
    ForwardTokenUnencrypted,
    QuotaKeyAnonymous,
    QuotaNameCluster,
    EncryptionWithoutProvider,
    OpNamesTooLong,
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
    /// Every rule, in the order of the rule table.
    pub const ALL: [Self; 33] = [
        Self::AloRequiresUnary,
        Self::AloRequiresIdempotency,
        Self::IdempotencyRequiresUnary,
        Self::IdempotencyField,
        Self::DedupWindowLtTimeout,
        Self::BroadcastRequiresUnary,
        Self::GroupSelectionUnicastOnly,
        Self::PreferredNeedsGroups,
        Self::TargetOnlyTargeted,
        Self::InstancePreferenceUnicastOnly,
        Self::InstancePreferenceWait,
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
        Self::StreamWindowItems,
        Self::StreamWindowBytes,
        Self::ErrorsResolve,
        Self::QuotaDefinition,
        Self::RedeliveriesAloOnly,
        Self::TokenForward,
        Self::ForwardTokenUnencrypted,
        Self::QuotaKeyAnonymous,
        Self::QuotaNameCluster,
        Self::EncryptionWithoutProvider,
        Self::OpNamesTooLong,
    ];

    /// The immutable code reported in error responses: never renamed, renumbered or reused.
    pub fn code(self) -> &'static str {
        match self {
            Self::AloRequiresUnary => "ALO_REQUIRES_UNARY",
            Self::AloRequiresIdempotency => "ALO_REQUIRES_IDEMPOTENCY",
            Self::IdempotencyRequiresUnary => "IDEMPOTENCY_REQUIRES_UNARY",
            Self::IdempotencyField => "IDEMPOTENCY_FIELD",
            Self::DedupWindowLtTimeout => "DEDUP_WINDOW_LT_TIMEOUT",
            Self::BroadcastRequiresUnary => "BROADCAST_REQUIRES_UNARY",
            Self::GroupSelectionUnicastOnly => "GROUP_SELECTION_UNICAST_ONLY",
            Self::PreferredNeedsGroups => "PREFERRED_NEEDS_GROUPS",
            Self::TargetOnlyTargeted => "TARGET_ONLY_TARGETED",
            Self::InstancePreferenceUnicastOnly => "INSTANCE_PREFERENCE_UNICAST_ONLY",
            Self::InstancePreferenceWait => "INSTANCE_PREFERENCE_WAIT",
            Self::CollectBroadcastOnly => "COLLECT_BROADCAST_ONLY",
            Self::QuorumValue => "QUORUM_VALUE",
            Self::RetrySafety => "RETRY_SAFETY",
            Self::RetryStreams => "RETRY_STREAMS",
            Self::RetryValues => "RETRY_VALUES",
            Self::AttemptTimeout => "ATTEMPT_TIMEOUT",
            Self::WaitLtTimeout => "WAIT_LT_TIMEOUT",
            Self::ProgressInterval => "PROGRESS_INTERVAL",
            Self::ScopeIdentityOnly => "SCOPE_IDENTITY_ONLY",
            Self::StreamOptionsStreamingOnly => "STREAM_OPTIONS_STREAMING_ONLY",
            Self::StreamAlo => "STREAM_ALO",
            Self::StreamWindowItems => "STREAM_WINDOW_ITEMS",
            Self::StreamWindowBytes => "STREAM_WINDOW_BYTES",
            Self::ErrorsResolve => "ERRORS_RESOLVE",
            Self::QuotaDefinition => "QUOTA_DEFINITION",
            Self::RedeliveriesAloOnly => "REDELIVERIES_ALO_ONLY",
            Self::TokenForward => "TOKEN_FORWARD",
            Self::ForwardTokenUnencrypted => "FORWARD_TOKEN_UNENCRYPTED",
            Self::QuotaKeyAnonymous => "QUOTA_KEY_ANONYMOUS",
            Self::QuotaNameCluster => "QUOTA_NAME_CLUSTER",
            Self::EncryptionWithoutProvider => "ENCRYPTION_WITHOUT_PROVIDER",
            Self::OpNamesTooLong => "OP_NAMES_TOO_LONG",
        }
    }

    pub fn severity(self) -> Severity {
        match self {
            Self::StreamOptionsStreamingOnly
            | Self::RedeliveriesAloOnly
            | Self::TokenForward
            | Self::ForwardTokenUnencrypted
            | Self::QuotaKeyAnonymous
            | Self::QuotaNameCluster => Severity::Warning,
            Self::AloRequiresUnary
            | Self::AloRequiresIdempotency
            | Self::IdempotencyRequiresUnary
            | Self::IdempotencyField
            | Self::DedupWindowLtTimeout
            | Self::BroadcastRequiresUnary
            | Self::GroupSelectionUnicastOnly
            | Self::PreferredNeedsGroups
            | Self::TargetOnlyTargeted
            | Self::InstancePreferenceUnicastOnly
            | Self::InstancePreferenceWait
            | Self::CollectBroadcastOnly
            | Self::QuorumValue
            | Self::RetrySafety
            | Self::RetryStreams
            | Self::RetryValues
            | Self::AttemptTimeout
            | Self::WaitLtTimeout
            | Self::ProgressInterval
            | Self::ScopeIdentityOnly
            | Self::StreamAlo
            | Self::StreamWindowItems
            | Self::StreamWindowBytes
            | Self::ErrorsResolve
            | Self::QuotaDefinition
            | Self::EncryptionWithoutProvider
            | Self::OpNamesTooLong => Severity::Error,
        }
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
