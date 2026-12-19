use ostrel_config::ConfigDuration;

use ostrel_gateway_proto::ostrel::{Delivery, RetryOn};

use super::*;
use crate::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

fn create_violations(policy: &EffectiveOpPolicy) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(&ResolvedOp::new(&method, policy))
}

const SAFE_FOR_AT_MOST_ONCE: [RetryOn; 5] = [
    RetryOn::NoResponders,
    RetryOn::Throttled,
    RetryOn::Overloaded,
    RetryOn::AppErrorRetryable,
    RetryOn::Unavailable,
];

#[test]
fn builtin_policy_breaks_no_retry_rule_on_any_exchange_pattern() {
    let policy = builtin_policy();
    for name in ["Create", "Watch", "Upload", "Chat"] {
        let method = fixture_method(name);

        assert_eq!(
            violations(&ResolvedOp::new(&method, &policy)),
            [],
            "rpc {name}"
        );
    }
}

#[test]
fn at_most_once_may_retry_on_every_safe_condition() {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = from_op(3);
    policy.retry.retry_on = from_op(SAFE_FOR_AT_MOST_ONCE.to_vec());

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn at_least_once_may_retry_on_every_condition() {
    let mut policy = builtin_policy();
    policy.delivery = from_op(Delivery::AtLeastOnce);
    policy.retry.max_attempts = from_op(3);
    let mut every_condition = SAFE_FOR_AT_MOST_ONCE.to_vec();
    every_condition.extend([
        RetryOn::ResponderLost,
        RetryOn::ResponderFailed,
        RetryOn::AttemptTimeout,
    ]);
    policy.retry.retry_on = from_op(every_condition);

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn at_most_once_retrying_on_unsafe_conditions_breaks_retry_safety() {
    let mut policy = builtin_policy();
    policy.retry.retry_on = Sourced::new(
        vec![
            RetryOn::NoResponders,
            RetryOn::ResponderLost,
            RetryOn::ResponderFailed,
            RetryOn::AttemptTimeout,
        ],
        SourceLayer::Service,
    );

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::RetrySafety,
            "acme.orders.v1.Orders#ostrel.service_defaults.retry.retry_on",
            "`AT_MOST_ONCE` delivery cannot retry on `RESPONDER_LOST`, `RESPONDER_FAILED`, `ATTEMPT_TIMEOUT`; it may retry only on `NO_RESPONDERS`, `THROTTLED`, `OVERLOADED`, `APP_ERROR_RETRYABLE`, `UNAVAILABLE`"
        )]
    );
}

#[test]
fn streaming_op_with_one_attempt_passes() {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = from_op(1);
    let method = fixture_method("Chat");

    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);
}

#[test]
fn streaming_op_with_retries_breaks_retry_streams() {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = from_op(2);
    let method = fixture_method("Watch");

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::RetryStreams,
            "acme.orders.v1.Orders/Watch#ostrel.op.retry.max_attempts",
            "the `REQUEST_STREAM` exchange pattern allows only 1 for `retry.max_attempts`, not 2"
        )]
    );
}

#[test]
fn retry_values_at_their_boundaries_pass() {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = from_op(1);
    policy.retry.backoff.initial = from_op(ConfigDuration::from_millis(1));
    policy.retry.backoff.multiplier = from_op(1.0);
    policy.retry.backoff.max = from_op(ConfigDuration::from_millis(1));

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn zero_max_attempts_breaks_retry_values() {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = from_op(0);

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::RetryValues,
            "acme.orders.v1.Orders/Create#ostrel.op.retry.max_attempts",
            "`retry.max_attempts` must be at least 1, not 0"
        )]
    );
}

#[test]
fn zero_initial_backoff_breaks_retry_values() {
    let mut policy = builtin_policy();
    policy.retry.backoff.initial = from_op(ConfigDuration::ZERO);

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::RetryValues,
            "acme.orders.v1.Orders/Create#ostrel.op.retry.backoff.initial",
            "`retry.backoff.initial` must be greater than 0s"
        )]
    );
}

#[test]
fn multiplier_below_one_or_not_finite_breaks_retry_values() {
    for (multiplier, shown) in [
        (0.999, "0.999"),
        (-1.0, "-1"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "inf"),
    ] {
        let mut policy = builtin_policy();
        policy.retry.backoff.multiplier = from_op(multiplier);

        assert_eq!(
            described(&create_violations(&policy)),
            [(
                SemanticRule::RetryValues,
                "acme.orders.v1.Orders/Create#ostrel.op.retry.backoff.multiplier",
                format!("`retry.backoff.multiplier` must be a finite number of at least 1.0, not {shown}")
                    .as_str()
            )],
            "multiplier {multiplier}"
        );
    }
}

#[test]
fn max_backoff_below_initial_breaks_retry_values() {
    let mut policy = builtin_policy();
    policy.retry.backoff.initial = from_op(ConfigDuration::from_secs(1));
    policy.retry.backoff.max = Sourced::new(ConfigDuration::from_millis(999), SourceLayer::Cluster);

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::RetryValues,
            "acme.orders.v1.Orders/Create#ostrel.op.retry.backoff.max",
            "`retry.backoff.max` 999ms is shorter than `retry.backoff.initial` 1s"
        )]
    );
}

#[test]
fn every_broken_retry_value_is_reported() {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = from_op(0);
    policy.retry.backoff.initial = from_op(ConfigDuration::ZERO);
    policy.retry.backoff.multiplier = from_op(0.5);
    policy.retry.backoff.max = from_op(ConfigDuration::ZERO);
    policy.retry.retry_on = from_op(vec![RetryOn::ResponderLost]);
    let method = fixture_method("Upload");

    let paths: Vec<(SemanticRule, String)> = violations(&ResolvedOp::new(&method, &policy))
        .into_iter()
        .map(|violation| (violation.rule, violation.path.to_string()))
        .collect();

    assert_eq!(
        paths,
        [
            (
                SemanticRule::RetrySafety,
                "acme.orders.v1.Orders/Upload#ostrel.op.retry.retry_on".to_owned()
            ),
            (
                SemanticRule::RetryStreams,
                "acme.orders.v1.Orders/Upload#ostrel.op.retry.max_attempts".to_owned()
            ),
            (
                SemanticRule::RetryValues,
                "acme.orders.v1.Orders/Upload#ostrel.op.retry.max_attempts".to_owned()
            ),
            (
                SemanticRule::RetryValues,
                "acme.orders.v1.Orders/Upload#ostrel.op.retry.backoff.initial".to_owned()
            ),
            (
                SemanticRule::RetryValues,
                "acme.orders.v1.Orders/Upload#ostrel.op.retry.backoff.multiplier".to_owned()
            ),
        ]
    );
}
