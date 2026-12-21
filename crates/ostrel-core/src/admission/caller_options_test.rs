use std::time::Duration;

use ostrel_config::ConfigDuration;
use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::group_selection;
use ostrel_registry::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};

use super::*;

fn policy_with_timeout(timeout: ConfigDuration) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.timeout = Sourced::new(timeout, SourceLayer::Op);
    policy
}

fn policy_with_wait(wait: ConfigDuration) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.wait_for_responder = Sourced::new(wait, SourceLayer::Op);
    policy
}

fn policy_with_attempts(attempts: u32) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.retry.max_attempts = Sourced::new(attempts, SourceLayer::Op);
    policy
}

fn policy_targeted() -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.group_selection.mode = Sourced::new(group_selection::Mode::Targeted, SourceLayer::Op);
    policy
}

/// A protobuf duration of `seconds` seconds.
fn duration(seconds: i64) -> prost_types::Duration {
    prost_types::Duration { seconds, nanos: 0 }
}

fn options(timeout: Option<prost_types::Duration>) -> CallOptions {
    CallOptions {
        timeout,
        wait_for_responder: None,
        max_attempts: None,
        target_group: None,
        idempotency_key: None,
        ..CallOptions::default()
    }
}

fn tighten(
    policy: &EffectiveOpPolicy,
    options: &CallOptions,
) -> Result<TightenedPolicy, Rejection> {
    tighten_caller_options(policy, options)
}

#[test]
fn a_shorter_timeout_is_accepted() {
    let policy = policy_with_timeout(ConfigDuration::from_secs(30));
    let mut options = options(Some(duration(10)));

    let tightened = tighten(&policy, &options);

    assert_eq!(
        tightened.map(|tightened| tightened.timeout),
        Ok(Duration::from_secs(10))
    );
    options.timeout = Some(duration(30));
    assert_eq!(
        tighten(&policy, &options).map(|tightened| tightened.timeout),
        Ok(Duration::from_secs(30)),
        "a timeout equal to the policy's is the policy's"
    );
}

#[test]
fn a_longer_timeout_is_clamped_to_the_policy() {
    let policy = policy_with_timeout(ConfigDuration::from_secs(30));
    let options = options(Some(duration(60)));

    assert_eq!(
        tighten(&policy, &options).map(|tightened| tightened.timeout),
        Ok(Duration::from_secs(30))
    );
}

#[test]
fn a_timeout_of_zero_or_less_is_rejected() {
    let policy = policy_with_timeout(ConfigDuration::from_secs(30));

    let rejected = [duration(0), duration(-1)].map(|timeout| {
        tighten(&policy, &options(Some(timeout))).map(|tightened| tightened.timeout)
    });

    assert_eq!(
        rejected,
        [
            Err(Rejection::TimeoutNotPositive),
            Err(Rejection::TimeoutNotPositive)
        ]
    );
}

fn nanos(seconds: i64, nanos: i32) -> prost_types::Duration {
    prost_types::Duration { seconds, nanos }
}

#[test]
fn a_timeout_keeps_whole_milliseconds_only() {
    let policy = policy_with_timeout(ConfigDuration::from_secs(30));

    let tightened = [
        nanos(10, 500_000),
        nanos(10, 999_999),
        nanos(0, 1_000_000),
        nanos(0, 1_999_999),
    ]
    .map(|timeout| tighten(&policy, &options(Some(timeout))).map(|tightened| tightened.timeout));

    assert_eq!(
        tightened,
        [
            Ok(Duration::from_secs(10)),
            Ok(Duration::from_secs(10)),
            Ok(Duration::from_millis(1)),
            Ok(Duration::from_millis(1)),
        ]
    );
}

#[test]
fn a_timeout_under_a_millisecond_is_rejected_where_the_call_could_not_keep_it() {
    let policy = policy_with_timeout(ConfigDuration::from_secs(30));

    let rejected = [nanos(0, 1), nanos(0, 999_999)].map(|timeout| {
        tighten(&policy, &options(Some(timeout))).map(|tightened| tightened.timeout)
    });

    assert_eq!(
        rejected,
        [
            Err(Rejection::TimeoutUnderAMillisecond),
            Err(Rejection::TimeoutUnderAMillisecond)
        ]
    );
}

#[test]
fn without_a_timeout_the_policy_timeout_is_kept() {
    let policy = policy_with_timeout(ConfigDuration::from_secs(30));

    assert_eq!(
        tighten(&policy, &options(None)).map(|tightened| tightened.timeout),
        Ok(Duration::from_secs(30))
    );
}

#[test]
fn a_shorter_wait_for_responder_is_accepted_and_a_longer_one_is_clamped() {
    let policy = policy_with_wait(ConfigDuration::from_secs(10));

    assert_eq!(
        (
            tighten(&policy, &options(None)).map(|tightened| tightened.wait_for_responder),
            {
                let mut options = options(None);
                options.wait_for_responder = Some(duration(5));
                tighten(&policy, &options).map(|tightened| tightened.wait_for_responder)
            },
            {
                let mut options = options(None);
                options.wait_for_responder = Some(duration(30));
                tighten(&policy, &options).map(|tightened| tightened.wait_for_responder)
            },
        ),
        (
            Ok(Duration::from_secs(10)),
            Ok(Duration::from_secs(5)),
            Ok(Duration::from_secs(10)),
        )
    );
}

#[test]
fn a_negative_wait_for_responder_is_rejected() {
    let policy = policy_with_wait(ConfigDuration::from_secs(10));
    let mut options = options(None);
    options.wait_for_responder = Some(duration(-1));

    assert_eq!(
        tighten(&policy, &options),
        Err(Rejection::WaitForResponderNegative)
    );
}

#[test]
fn a_wait_for_responder_of_zero_is_accepted() {
    let policy = policy_with_wait(ConfigDuration::from_secs(10));
    let mut options = options(None);
    options.wait_for_responder = Some(duration(0));

    assert_eq!(
        tighten(&policy, &options).map(|tightened| tightened.wait_for_responder),
        Ok(Duration::ZERO)
    );
}

#[test]
fn fewer_attempts_are_accepted_and_more_are_clamped_to_the_policy() {
    let policy = policy_with_attempts(3);

    let attempts = [Some(1), Some(3), Some(5), None].map(|max_attempts| {
        let mut options = options(None);
        options.max_attempts = max_attempts;
        tighten(&policy, &options).map(|tightened| tightened.max_attempts)
    });

    assert_eq!(attempts, [Ok(1), Ok(3), Ok(3), Ok(3)]);
}

#[test]
fn a_target_group_is_accepted_when_the_op_selects_targets() {
    let policy = policy_targeted();
    let mut options = options(None);
    options.target_group = Some("tenant-acme".parse().unwrap());

    assert_eq!(
        tighten(&policy, &options).map(|tightened| tightened.target_group),
        Ok(Some(GroupName::try_from("tenant-acme").unwrap()))
    );
}

#[test]
fn a_target_group_is_rejected_when_the_op_does_not_select_targets() {
    let policy = builtin_policy();
    let mut options = options(None);
    options.target_group = Some("tenant-acme".parse().unwrap());

    assert_eq!(
        tighten(&policy, &options),
        Err(Rejection::TargetGroupNotTargeted)
    );
}

#[test]
fn an_idempotency_key_is_accepted_only_when_the_op_takes_one() {
    let mut idempotent = builtin_policy();
    idempotent.idempotency.key_source = Sourced::new(
        Some(ostrel_registry::op_policy::IdempotencyKeySource::Header),
        SourceLayer::Op,
    );
    let mut options = options(None);
    options.idempotency_key = Some("key-1".to_owned());

    assert_eq!(
        tighten(&idempotent, &options).map(|tightened| tightened.idempotency_key),
        Ok(Some("key-1".to_owned()))
    );
    assert_eq!(
        tighten(&builtin_policy(), &options),
        Err(Rejection::IdempotencyKeyNotAccepted)
    );
}

#[test]
fn the_caller_never_loosens_a_policy_field() {
    let policy = policy_with_timeout(ConfigDuration::from_secs(30));
    let mut options = options(Some(duration(300)));
    options.wait_for_responder = Some(duration(300));
    options.max_attempts = Some(100);

    let tightened = tighten(&policy, &options).unwrap();

    assert_eq!(
        (
            tightened.timeout,
            tightened.wait_for_responder,
            tightened.max_attempts
        ),
        (Duration::from_secs(30), Duration::ZERO, 1)
    );
}

#[test]
fn a_caller_target_group_is_matched_against_the_computed_target() {
    let computed: GroupName = "tenant-acme".parse().unwrap();
    let other: GroupName = "tenant-globex".parse().unwrap();

    assert_eq!(
        match_target_group(Some(&computed), None),
        Ok(computed.clone())
    );
    assert_eq!(
        match_target_group(Some(&computed), Some(&computed)),
        Ok(computed.clone())
    );
    assert_eq!(
        match_target_group(Some(&computed), Some(&other)),
        Err(Rejection::TargetGroupMismatch { requested: other })
    );
}

#[test]
fn a_caller_target_group_is_the_target_when_the_op_computes_none() {
    let requested: GroupName = "tenant-acme".parse().unwrap();

    assert_eq!(
        match_target_group(None, Some(&requested)),
        Ok(requested.clone())
    );
    assert_eq!(
        match_target_group(None, None),
        Err(Rejection::TargetGroupMissing)
    );
}
