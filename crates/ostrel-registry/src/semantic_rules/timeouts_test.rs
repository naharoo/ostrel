use ostrel_config::ConfigDuration;

use super::*;
use crate::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

fn create_violations(policy: &EffectiveOpPolicy) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(&ResolvedOp::new(&method, policy))
}

fn with_timeout(timeout: ConfigDuration) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.timeout = from_op(timeout);
    policy
}

#[test]
fn builtin_policy_breaks_no_timeout_rule() {
    assert_eq!(create_violations(&builtin_policy()), []);
}

#[test]
fn attempt_timeout_equal_to_timeout_passes() {
    let mut policy = with_timeout(ConfigDuration::from_secs(30));
    policy.attempt_timeout = from_op(Some(ConfigDuration::from_secs(30)));

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn attempt_timeout_longer_than_timeout_breaks_attempt_timeout() {
    let mut policy = with_timeout(ConfigDuration::from_secs(30));
    policy.attempt_timeout = Sourced::new(
        Some(ConfigDuration::from_millis(30_001)),
        SourceLayer::Service,
    );

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::AttemptTimeout,
            "acme.orders.v1.Orders#ostrel.service_defaults.attempt_timeout",
            "`attempt_timeout` 30s1ms is longer than `timeout` 30s"
        )]
    );
}

#[test]
fn wait_for_responder_just_below_timeout_passes() {
    let mut policy = with_timeout(ConfigDuration::from_secs(30));
    policy.wait_for_responder = from_op(ConfigDuration::from_millis(29_999));

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn wait_for_responder_equal_to_timeout_breaks_wait_lt_timeout() {
    let mut policy = with_timeout(ConfigDuration::from_secs(30));
    policy.wait_for_responder = from_op(ConfigDuration::from_secs(30));

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::WaitLtTimeout,
            "acme.orders.v1.Orders/Create#ostrel.op.wait_for_responder",
            "`wait_for_responder` 30s is not shorter than `timeout` 30s"
        )]
    );
}

#[test]
fn progress_interval_at_the_minimum_and_below_timeout_passes() {
    let mut policy = with_timeout(ConfigDuration::from_millis(5_001));
    policy.progress_interval = from_op(Some(ConfigDuration::from_secs(5)));

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn progress_interval_below_five_seconds_breaks_progress_interval() {
    let mut policy = builtin_policy();
    policy.progress_interval = from_op(Some(ConfigDuration::from_millis(4_999)));

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::ProgressInterval,
            "acme.orders.v1.Orders/Create#ostrel.op.progress_interval",
            "`progress_interval` 4s999ms is shorter than the minimum 5s"
        )]
    );
}

#[test]
fn progress_interval_not_shorter_than_timeout_breaks_progress_interval() {
    let mut policy = with_timeout(ConfigDuration::from_mins(1));
    policy.progress_interval = from_op(Some(ConfigDuration::from_mins(1)));

    assert_eq!(
        described(&create_violations(&policy)),
        [(
            SemanticRule::ProgressInterval,
            "acme.orders.v1.Orders/Create#ostrel.op.progress_interval",
            "`progress_interval` 1m is not shorter than `timeout` 1m"
        )]
    );
}

#[test]
fn progress_interval_breaking_both_bounds_is_reported_twice() {
    let mut policy = with_timeout(ConfigDuration::from_secs(2));
    policy.progress_interval = from_op(Some(ConfigDuration::from_secs(3)));

    assert_eq!(
        described(&create_violations(&policy)),
        [
            (
                SemanticRule::ProgressInterval,
                "acme.orders.v1.Orders/Create#ostrel.op.progress_interval",
                "`progress_interval` 3s is shorter than the minimum 5s"
            ),
            (
                SemanticRule::ProgressInterval,
                "acme.orders.v1.Orders/Create#ostrel.op.progress_interval",
                "`progress_interval` 3s is not shorter than `timeout` 2s"
            ),
        ]
    );
}

#[test]
fn every_broken_timeout_rule_is_reported() {
    let mut policy = with_timeout(ConfigDuration::from_secs(1));
    policy.attempt_timeout = from_op(Some(ConfigDuration::from_secs(2)));
    policy.wait_for_responder = from_op(ConfigDuration::from_secs(1));

    let rules: Vec<SemanticRule> = create_violations(&policy)
        .into_iter()
        .map(|violation| violation.rule)
        .collect();

    assert_eq!(
        rules,
        [SemanticRule::AttemptTimeout, SemanticRule::WaitLtTimeout]
    );
}
