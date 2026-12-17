use super::*;

#[test]
fn every_rule_has_its_immutable_code_in_table_order() {
    let codes: Vec<&str> = SemanticRule::ALL.iter().map(|rule| rule.code()).collect();

    assert_eq!(
        codes,
        [
            "ALO_REQUIRES_UNARY",
            "ALO_REQUIRES_IDEMPOTENCY",
            "IDEMPOTENCY_REQUIRES_UNARY",
            "IDEMPOTENCY_FIELD",
            "DEDUP_WINDOW_LT_TIMEOUT",
            "BROADCAST_REQUIRES_UNARY",
            "GROUP_SELECTION_UNICAST_ONLY",
            "PREFERRED_NEEDS_GROUPS",
            "TARGET_ONLY_TARGETED",
            "INSTANCE_PREFERENCE_UNICAST_ONLY",
            "INSTANCE_PREFERENCE_WAIT",
            "COLLECT_BROADCAST_ONLY",
            "QUORUM_VALUE",
            "RETRY_SAFETY",
            "RETRY_STREAMS",
            "RETRY_VALUES",
            "ATTEMPT_TIMEOUT",
            "WAIT_LT_TIMEOUT",
            "PROGRESS_INTERVAL",
            "SCOPE_IDENTITY_ONLY",
            "STREAM_OPTIONS_STREAMING_ONLY",
            "STREAM_ALO",
            "STREAM_WINDOW_ITEMS",
            "STREAM_WINDOW_BYTES",
            "ERRORS_RESOLVE",
            "QUOTA_DEFINITION",
            "REDELIVERIES_ALO_ONLY",
            "TOKEN_FORWARD",
            "FORWARD_TOKEN_UNENCRYPTED",
            "QUOTA_KEY_ANONYMOUS",
            "QUOTA_NAME_CLUSTER",
            "ENCRYPTION_WITHOUT_PROVIDER",
            "OP_NAMES_TOO_LONG",
        ]
    );
}

#[test]
fn rule_order_is_the_order_of_all() {
    let mut sorted = SemanticRule::ALL;
    sorted.sort();

    assert_eq!(sorted, SemanticRule::ALL);
}

#[test]
fn rule_displays_as_its_code() {
    assert_eq!(SemanticRule::RetrySafety.to_string(), "RETRY_SAFETY");
}

#[test]
fn only_ignored_settings_are_warnings() {
    let warnings: Vec<SemanticRule> = SemanticRule::ALL
        .into_iter()
        .filter(|rule| rule.severity() == Severity::Warning)
        .collect();

    assert_eq!(
        warnings,
        [
            SemanticRule::StreamOptionsStreamingOnly,
            SemanticRule::RedeliveriesAloOnly,
            SemanticRule::TokenForward,
            SemanticRule::ForwardTokenUnencrypted,
            SemanticRule::QuotaKeyAnonymous,
            SemanticRule::QuotaNameCluster,
        ]
    );
}

#[test]
fn every_other_rule_is_an_error() {
    assert_eq!(
        SemanticRule::ALL
            .into_iter()
            .filter(|rule| rule.severity() == Severity::Error)
            .count(),
        27
    );
}
