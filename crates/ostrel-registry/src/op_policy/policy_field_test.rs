use super::*;

#[test]
fn every_op_policy_field_has_its_options_path() {
    let paths: Vec<&str> = PolicyField::ALL.iter().map(|field| field.path()).collect();

    assert_eq!(
        paths,
        [
            "dispatch",
            "delivery",
            "timeout",
            "attempt_timeout",
            "wait_for_responder",
            "idempotency.source",
            "idempotency.window",
            "idempotency.scope",
            "idempotency.max_cached_result_bytes",
            "retry.max_attempts",
            "retry.backoff.initial",
            "retry.backoff.multiplier",
            "retry.backoff.max",
            "retry.backoff.jitter",
            "retry.retry_on",
            "retry.prefer_different_responder",
            "max_redeliveries",
            "errors",
            "authz.call",
            "authz.serve",
            "authz.cancel",
            "expose",
            "group_selection.mode",
            "group_selection.preferred",
            "group_selection.target",
            "group_selection.prefer_instance_labels",
            "group_selection.prefer_instance_wait",
            "collect.policy",
            "collect.quorum",
            "stream.window_items",
            "stream.window_bytes",
            "stream.max_item_bytes",
            "stream.max_items",
            "stream.idle_timeout",
            "stream.validate_items",
            "progress_interval",
            "quotas",
            "max_request_bytes",
            "max_response_bytes",
            "group_max_in_flight",
            "result_retention",
            "encrypt_payloads",
            "inspectable",
            "log_payloads",
            "json_unknown_fields",
            "forward_token",
        ]
    );
}

#[test]
fn policy_field_displays_as_its_path() {
    assert_eq!(
        PolicyField::RetryBackoffInitial.to_string(),
        "retry.backoff.initial"
    );
}
