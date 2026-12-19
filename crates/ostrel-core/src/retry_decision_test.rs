use std::num::NonZeroU64;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Executed, Outcome, OutcomeCode};
use ostrel_gateway_proto::ostrel::{Delivery, Jitter, RetryOn};
use ostrel_proto::ostrel::internal::v1::policy_snapshot;
use proptest::prelude::*;

use super::*;

const SECOND: Duration = Duration::from_secs(1);

fn at(seconds: i64) -> Ts {
    Ts::try_from(seconds * 1_000_000).expect("a small instant")
}

fn outcome(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

fn attempt_timeout() -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        detail_code: "ATTEMPT_TIMEOUT".to_owned(),
        executed: Executed::Unknown.into(),
        ..Outcome::default()
    }
}

fn retryable_app_error() -> Outcome {
    Outcome {
        code: OutcomeCode::AppError.into(),
        executed: Executed::Yes.into(),
        app_error: Some(AppError {
            r#type: "busy".to_owned(),
            retryable: true,
            ..AppError::default()
        }),
        ..Outcome::default()
    }
}

fn rule(retry_on: &[RetryOn]) -> RetryRule {
    RetryRule {
        max_attempts: 5,
        initial: SECOND,
        multiplier: 2.0,
        max: Duration::from_secs(10),
        jitter: Jitter::None,
        retry_on: retry_on.to_vec(),
        prefer_different_responder: false,
    }
}

const SHORTEST: BackoffDraw<'static> = BackoffDraw { below: &|_bound| 0 };
const LONGEST: BackoffDraw<'static> = BackoffDraw {
    below: &|bound| bound.get() - 1,
};

struct Case {
    rule: RetryRule,
    delivery: Delivery,
    outcome: Outcome,
    retries: u32,
    now: Ts,
    deadline: Ts,
    timeout: Duration,
    attempt_timeout: Option<Duration>,
}

impl Case {
    fn of(outcome: Outcome, retry_on: &[RetryOn]) -> Self {
        Self {
            rule: rule(retry_on),
            delivery: Delivery::AtLeastOnce,
            outcome,
            retries: 0,
            now: at(100),
            deadline: at(160),
            timeout: Duration::from_secs(60),
            attempt_timeout: None,
        }
    }

    fn decide(&self, draw: &BackoffDraw<'_>) -> Option<Ts> {
        retry_at(
            &RetryQuery {
                rule: &self.rule,
                delivery: self.delivery,
                outcome: &self.outcome,
                retries: self.retries,
                now: self.now,
                deadline: self.deadline,
                timeout: self.timeout,
                attempt_timeout: self.attempt_timeout,
            },
            draw,
        )
    }
}

#[test]
fn every_attempt_level_outcome_maps_to_the_retry_on_value_of_its_name() {
    let expected = [
        (OutcomeCode::NoResponders, RetryOn::NoResponders),
        (OutcomeCode::Throttled, RetryOn::Throttled),
        (OutcomeCode::Overloaded, RetryOn::Overloaded),
        (OutcomeCode::Unavailable, RetryOn::Unavailable),
        (OutcomeCode::ResponderLost, RetryOn::ResponderLost),
        (OutcomeCode::ResponderFailed, RetryOn::ResponderFailed),
    ];
    for (code, retry_on) in expected {
        assert_eq!(retry_on_of(&outcome(code)), Some(retry_on), "{code:?}");
    }
}

#[test]
fn a_retryable_declared_error_maps_to_app_error_retryable() {
    assert_eq!(
        retry_on_of(&retryable_app_error()),
        Some(RetryOn::AppErrorRetryable)
    );
}

#[test]
fn a_declared_error_that_is_not_retryable_maps_to_nothing() {
    let mut declared = retryable_app_error();
    declared.app_error = Some(AppError {
        r#type: "invalid".to_owned(),
        retryable: false,
        ..AppError::default()
    });
    assert_eq!(retry_on_of(&declared), None);
}

#[test]
fn an_app_error_with_no_declared_error_maps_to_nothing() {
    assert_eq!(retry_on_of(&outcome(OutcomeCode::AppError)), None);
}

#[test]
fn an_attempt_timeout_maps_to_attempt_timeout_and_a_call_level_deadline_to_nothing() {
    assert_eq!(
        retry_on_of(&attempt_timeout()),
        Some(RetryOn::AttemptTimeout)
    );
    assert_eq!(retry_on_of(&outcome(OutcomeCode::DeadlineExceeded)), None);
}

#[test]
fn the_outcomes_no_policy_retries_map_to_nothing() {
    for code in [
        OutcomeCode::Ok,
        OutcomeCode::Rejected,
        OutcomeCode::Cancelled,
        OutcomeCode::IdempotencyConflict,
        OutcomeCode::ResultExpired,
        OutcomeCode::Internal,
        OutcomeCode::StreamInterrupted,
        OutcomeCode::Incomplete,
    ] {
        assert_eq!(retry_on_of(&outcome(code)), None, "{code:?}");
    }
}

#[test]
fn an_outcome_in_retry_on_is_retried_after_the_initial_backoff() {
    let case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    assert_eq!(case.decide(&SHORTEST), Some(at(101)));
}

#[test]
fn an_outcome_outside_retry_on_is_final() {
    let case = Case::of(outcome(OutcomeCode::Overloaded), &[RetryOn::NoResponders]);
    assert_eq!(case.decide(&SHORTEST), None);
}

#[test]
fn an_outcome_no_policy_retries_is_final_whatever_retry_on_lists() {
    let case = Case::of(outcome(OutcomeCode::Rejected), &[RetryOn::NoResponders]);
    assert_eq!(case.decide(&SHORTEST), None);
}

#[test]
fn an_at_most_once_call_never_retries_where_a_handler_might_have_run() {
    for (ended, retry_on) in [
        (outcome(OutcomeCode::ResponderLost), RetryOn::ResponderLost),
        (
            outcome(OutcomeCode::ResponderFailed),
            RetryOn::ResponderFailed,
        ),
        (attempt_timeout(), RetryOn::AttemptTimeout),
    ] {
        let mut case = Case::of(ended, &[retry_on]);
        case.delivery = Delivery::AtMostOnce;
        assert_eq!(case.decide(&SHORTEST), None, "{retry_on:?}");
        case.delivery = Delivery::AtLeastOnce;
        assert!(case.decide(&SHORTEST).is_some(), "{retry_on:?}");
    }
}

#[test]
fn an_at_most_once_call_retries_what_ran_no_handler() {
    for (ended, retry_on) in [
        (outcome(OutcomeCode::NoResponders), RetryOn::NoResponders),
        (outcome(OutcomeCode::Throttled), RetryOn::Throttled),
        (outcome(OutcomeCode::Overloaded), RetryOn::Overloaded),
        (outcome(OutcomeCode::Unavailable), RetryOn::Unavailable),
        (retryable_app_error(), RetryOn::AppErrorRetryable),
    ] {
        let mut case = Case::of(ended, &[retry_on]);
        case.delivery = Delivery::AtMostOnce;
        assert!(case.decide(&SHORTEST).is_some(), "{retry_on:?}");
    }
}

#[test]
fn the_last_attempt_is_final() {
    let mut case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    case.rule.max_attempts = 3;
    case.retries = 1;
    assert!(case.decide(&SHORTEST).is_some());
    case.retries = 2;
    assert_eq!(case.decide(&SHORTEST), None);
}

#[test]
fn a_policy_of_one_attempt_never_retries() {
    let mut case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    case.rule.max_attempts = 1;
    assert_eq!(case.decide(&SHORTEST), None);
}

#[test]
fn the_backoff_grows_by_its_multiplier_per_retry() {
    let delays: Vec<_> = (1..=4)
        .map(|retry| backoff_delay(&rule(&[]), retry, None, &SHORTEST))
        .collect();
    assert_eq!(
        delays,
        [SECOND, 2 * SECOND, 4 * SECOND, 8 * SECOND],
        "no jitter: initial x multiplier^(k-1)"
    );
}

#[test]
fn the_backoff_stops_growing_at_its_maximum() {
    assert_eq!(
        backoff_delay(&rule(&[]), 5, None, &SHORTEST),
        Duration::from_secs(10)
    );
    assert_eq!(
        backoff_delay(&rule(&[]), u32::MAX, None, &SHORTEST),
        Duration::from_secs(10)
    );
}

#[test]
fn no_jitter_ignores_the_draw() {
    assert_eq!(backoff_delay(&rule(&[]), 2, None, &LONGEST), 2 * SECOND);
}

#[test]
fn full_jitter_spans_zero_to_the_base() {
    let mut full = rule(&[]);
    full.jitter = Jitter::Full;
    assert_eq!(backoff_delay(&full, 2, None, &SHORTEST), Duration::ZERO);
    assert_eq!(backoff_delay(&full, 2, None, &LONGEST), 2 * SECOND);
}

#[test]
fn equal_jitter_spans_half_the_base_to_the_base() {
    let mut equal = rule(&[]);
    equal.jitter = Jitter::Equal;
    assert_eq!(backoff_delay(&equal, 2, None, &SHORTEST), SECOND);
    assert_eq!(backoff_delay(&equal, 2, None, &LONGEST), 2 * SECOND);
}

#[test]
fn equal_jitter_of_an_odd_number_of_microseconds_spans_the_half_rounded_down_to_the_whole() {
    let mut equal = rule(&[]);
    equal.jitter = Jitter::Equal;
    equal.initial = Duration::from_micros(1_000_001);
    assert_eq!(
        backoff_delay(&equal, 1, None, &SHORTEST),
        Duration::from_millis(500)
    );
    assert_eq!(
        backoff_delay(&equal, 1, None, &LONGEST),
        Duration::from_micros(1_000_001)
    );
}

#[test]
fn a_draw_at_the_bound_wraps_inside_the_jitter() {
    let mut full = rule(&[]);
    full.jitter = Jitter::Full;
    let at_the_bound = BackoffDraw {
        below: &|bound| bound.get(),
    };
    assert_eq!(backoff_delay(&full, 2, None, &at_the_bound), Duration::ZERO);
}

#[test]
fn the_retry_after_of_an_outcome_is_a_floor_of_the_delay() {
    assert_eq!(
        backoff_delay(&rule(&[]), 1, Some(5 * SECOND), &SHORTEST),
        5 * SECOND
    );
    assert_eq!(
        backoff_delay(&rule(&[]), 3, Some(SECOND), &SHORTEST),
        4 * SECOND
    );
}

#[test]
fn the_retry_after_floor_may_pass_the_backoff_maximum() {
    assert_eq!(
        backoff_delay(&rule(&[]), 1, Some(30 * SECOND), &SHORTEST),
        30 * SECOND
    );
}

#[test]
fn a_throttled_outcome_retries_no_earlier_than_its_retry_after() {
    let mut throttled = outcome(OutcomeCode::Throttled);
    throttled.retry_after = Some(prost_types::Duration {
        seconds: 7,
        nanos: 0,
    });
    let case = Case::of(throttled, &[RetryOn::Throttled]);
    assert_eq!(case.decide(&SHORTEST), Some(at(107)));
}

fn throttled_after(seconds: i64, nanos: i32) -> Outcome {
    let mut throttled = outcome(OutcomeCode::Throttled);
    throttled.retry_after = Some(prost_types::Duration { seconds, nanos });
    throttled
}

#[test]
fn the_nanoseconds_of_a_retry_after_count_in_its_floor() {
    let case = Case::of(throttled_after(0, 500_000_000), &[RetryOn::Throttled]);
    assert_eq!(
        case.decide(&SHORTEST),
        Some(Ts::try_from(101_000_000).expect("an instant")),
        "the backoff of 1 s is above the floor of 0.5 s"
    );
    let mut quick = Case::of(throttled_after(1, 500_000_000), &[RetryOn::Throttled]);
    quick.rule.initial = Duration::from_millis(100);
    assert_eq!(
        quick.decide(&SHORTEST),
        Some(Ts::try_from(101_500_000).expect("an instant")),
        "1.5 s is the floor, 0.1 s the backoff"
    );
}

#[test]
fn negative_nanoseconds_of_a_retry_after_make_it_no_floor() {
    let mut case = Case::of(throttled_after(7, -1), &[RetryOn::Throttled]);
    case.rule.initial = Duration::from_millis(100);
    assert_eq!(
        case.decide(&SHORTEST),
        Some(Ts::try_from(100_100_000).expect("an instant"))
    );
}

#[test]
fn a_retry_after_that_alone_pushes_the_retry_past_the_headroom_makes_the_outcome_final() {
    let mut fits = Case::of(throttled_after(54, 0), &[RetryOn::Throttled]);
    fits.deadline = at(160);
    let mut late = Case::of(throttled_after(55, 0), &[RetryOn::Throttled]);
    late.deadline = at(160);

    assert_eq!(
        fits.decide(&SHORTEST),
        Some(at(154)),
        "154 s + 6 s of headroom reaches the deadline"
    );
    assert_eq!(late.decide(&SHORTEST), None, "155 s + 6 s passes it");
}

#[test]
fn a_negative_retry_after_is_no_floor() {
    let mut throttled = outcome(OutcomeCode::Throttled);
    throttled.retry_after = Some(prost_types::Duration {
        seconds: -7,
        nanos: 0,
    });
    let case = Case::of(throttled, &[RetryOn::Throttled]);
    assert_eq!(case.decide(&SHORTEST), Some(at(101)));
}

#[test]
fn without_an_attempt_timeout_a_retry_leaves_a_tenth_of_the_timeout_before_the_deadline() {
    let mut case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    case.rule.initial = 10 * SECOND;
    case.timeout = Duration::from_secs(60);
    case.deadline = at(116);
    assert_eq!(
        case.decide(&SHORTEST),
        Some(at(110)),
        "headroom is 6 s: 110 <= 110"
    );
    case.deadline = at(115);
    assert_eq!(case.decide(&SHORTEST), None, "110 > 109");
}

#[test]
fn the_headroom_is_at_least_a_hundred_milliseconds() {
    let mut case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    case.timeout = Duration::from_millis(500);
    case.rule.initial = SECOND;
    case.deadline = Ts::try_from(101_100_000).expect("an instant");
    assert_eq!(
        case.decide(&SHORTEST),
        Some(at(101)),
        "101 s <= 101.1 s - 100 ms"
    );
    case.deadline = Ts::try_from(101_099_999).expect("an instant");
    assert_eq!(case.decide(&SHORTEST), None);
}

#[test]
fn with_an_attempt_timeout_the_retry_must_finish_within_the_deadline() {
    let mut case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    case.attempt_timeout = Some(Duration::from_secs(20));
    case.deadline = at(121);
    assert_eq!(case.decide(&SHORTEST), Some(at(101)), "101 + 20 <= 121");
    case.deadline = at(120);
    assert_eq!(case.decide(&SHORTEST), None, "101 + 20 > 120");
}

#[test]
fn a_retry_whose_instant_overflows_is_final() {
    let mut case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    case.now = Ts::try_from(i64::MAX - 1).expect("an instant");
    case.deadline = Ts::try_from(i64::MAX).expect("an instant");
    assert_eq!(case.decide(&SHORTEST), None);
}

#[test]
fn a_retry_whose_headroom_overflows_is_final() {
    let mut case = Case::of(outcome(OutcomeCode::NoResponders), &[RetryOn::NoResponders]);
    case.now = Ts::try_from(i64::MAX - 1_000_000).expect("an instant");
    case.deadline = Ts::try_from(i64::MAX).expect("an instant");
    assert_eq!(case.decide(&SHORTEST), None);
}

fn snapshot_retry() -> policy_snapshot::Retry {
    policy_snapshot::Retry {
        max_attempts: 4,
        backoff: Some(policy_snapshot::Backoff {
            initial_ms: 250,
            multiplier: 1.5,
            max_ms: 8_000,
            jitter: Jitter::Equal.into(),
        }),
        retry_on: vec![RetryOn::NoResponders.into(), RetryOn::ResponderLost.into()],
        prefer_different_responder: true,
    }
}

#[test]
fn a_rule_is_read_from_the_retry_of_a_policy_snapshot() {
    assert_eq!(
        RetryRule::of_snapshot(&snapshot_retry()),
        Ok(RetryRule {
            max_attempts: 4,
            initial: Duration::from_millis(250),
            multiplier: 1.5,
            max: Duration::from_secs(8),
            jitter: Jitter::Equal,
            retry_on: vec![RetryOn::NoResponders, RetryOn::ResponderLost],
            prefer_different_responder: true,
        })
    );
}

#[test]
fn a_snapshot_without_backoff_is_refused() {
    let mut retry = snapshot_retry();
    retry.backoff = None;
    assert_eq!(
        RetryRule::of_snapshot(&retry),
        Err(RetryRuleError::NoBackoff)
    );
}

#[test]
fn a_snapshot_with_no_attempts_is_refused() {
    let mut retry = snapshot_retry();
    retry.max_attempts = 0;
    assert_eq!(
        RetryRule::of_snapshot(&retry),
        Err(RetryRuleError::NoAttempts)
    );
}

#[test]
fn a_snapshot_with_an_unknown_jitter_is_refused() {
    let mut retry = snapshot_retry();
    retry.backoff.as_mut().expect("a backoff").jitter = 99;
    assert_eq!(
        RetryRule::of_snapshot(&retry),
        Err(RetryRuleError::UnknownJitter { value: 99 })
    );
    retry.backoff.as_mut().expect("a backoff").jitter = Jitter::Unspecified.into();
    assert_eq!(
        RetryRule::of_snapshot(&retry),
        Err(RetryRuleError::UnknownJitter { value: 0 })
    );
}

#[test]
fn a_snapshot_with_an_unknown_retry_on_is_refused() {
    let mut retry = snapshot_retry();
    retry.retry_on.push(77);
    assert_eq!(
        RetryRule::of_snapshot(&retry),
        Err(RetryRuleError::UnknownRetryOn { value: 77 })
    );
}

#[test]
fn a_snapshot_with_a_multiplier_of_exactly_one_is_a_constant_backoff() {
    let mut retry = snapshot_retry();
    retry.backoff.as_mut().expect("a backoff").multiplier = 1.0;

    let mut rule = RetryRule::of_snapshot(&retry).expect("a multiplier of one is allowed");
    rule.jitter = Jitter::None;

    assert_eq!(rule.multiplier.to_bits(), 1.0_f64.to_bits());
    assert_eq!(backoff_delay(&rule, 1, None, &SHORTEST), rule.initial);
    assert_eq!(backoff_delay(&rule, 4, None, &SHORTEST), rule.initial);
}

#[test]
fn a_snapshot_with_a_multiplier_below_one_is_refused() {
    for multiplier in [0.5, f64::NAN, f64::INFINITY, -2.0] {
        let mut retry = snapshot_retry();
        retry.backoff.as_mut().expect("a backoff").multiplier = multiplier;
        assert_eq!(
            RetryRule::of_snapshot(&retry),
            Err(RetryRuleError::MultiplierBelowOne),
            "{multiplier}"
        );
    }
}

fn jitters() -> impl Strategy<Value = Jitter> {
    prop_oneof![Just(Jitter::None), Just(Jitter::Full), Just(Jitter::Equal)]
}

proptest! {
    #[test]
    fn a_delay_without_a_floor_stays_between_the_jitter_bounds_of_the_backoff_the_rule_states(
        jitter in jitters(),
        initial_ms in 1_u64..5_000,
        doublings in 0_u32..12,
        max_ms in 1_u64..60_000,
        drawn in any::<u64>(),
    ) {
        let rule = RetryRule {
            max_attempts: 50,
            initial: Duration::from_millis(initial_ms),
            multiplier: 2.0,
            max: Duration::from_millis(max_ms),
            jitter,
            retry_on: Vec::new(),
            prefer_different_responder: false,
        };
        let below = move |bound: NonZeroU64| drawn % bound;
        let delay = backoff_delay(&rule, doublings + 1, None, &BackoffDraw { below: &below });
        let base_us = (initial_ms * 1000 * (1_u64 << doublings)).min(max_ms * 1000);
        let (lowest, highest) = match jitter {
            Jitter::Full => (0, base_us),
            Jitter::Equal => (base_us / 2, base_us),
            Jitter::None | Jitter::Unspecified => (base_us, base_us),
        };
        let delay_us = u64::try_from(delay.as_micros()).expect("small");
        prop_assert!(lowest <= delay_us && delay_us <= highest, "{lowest} <= {delay_us} <= {highest}");
    }

    #[test]
    fn a_delay_is_never_below_the_retry_after_it_carried(
        jitter in jitters(),
        retry in 1_u32..40,
        retry_after_ms in 0_u64..120_000,
        drawn in any::<u64>(),
    ) {
        let mut rule = rule(&[]);
        rule.jitter = jitter;
        let below = move |bound: NonZeroU64| drawn % bound;
        let floor = Duration::from_millis(retry_after_ms);
        let delay = backoff_delay(&rule, retry, Some(floor), &BackoffDraw { below: &below });
        prop_assert!(delay >= floor);
    }

    #[test]
    fn a_retry_is_scheduled_exactly_when_its_backoff_and_the_headroom_fit_before_the_deadline(
        initial_ms in 1_u64..6_000,
        retries in 0_u32..7,
        retry_after_ms in proptest::option::of(0_u64..30_000),
        timeout_ms in 1_u64..600_000,
        now_s in 0_i64..1_000,
        left_ms in 0_i64..700_000,
        attempt_timeout_s in proptest::option::of(1_u64..300),
    ) {
        let outcome = retry_after_ms.map_or_else(
            || outcome(OutcomeCode::NoResponders),
            |ms| {
                let mut throttled = outcome(OutcomeCode::Throttled);
                throttled.retry_after = Some(prost_types::Duration {
                    seconds: i64::try_from(ms / 1000).expect("small"),
                    nanos: i32::try_from(ms % 1000 * 1_000_000).expect("small"),
                });
                throttled
            },
        );
        let retry_on = if retry_after_ms.is_some() { RetryOn::Throttled } else { RetryOn::NoResponders };
        let mut case = Case::of(outcome, &[retry_on]);
        case.rule.initial = Duration::from_millis(initial_ms);
        case.retries = retries;
        case.timeout = Duration::from_millis(timeout_ms);
        case.now = at(now_s);
        case.deadline = Ts::try_from(now_s * 1_000_000 + left_ms * 1000).expect("an instant");
        case.attempt_timeout = attempt_timeout_s.map(Duration::from_secs);

        let backoff_us = (initial_ms * 1000 * (1_u64 << retries)).min(10_000_000);
        let delay_us = backoff_us.max(retry_after_ms.map_or(0, |ms| ms * 1000));
        let headroom_us = case.attempt_timeout.map_or_else(
            || (timeout_ms * 100).max(100_000),
            |attempt_timeout| attempt_timeout.as_secs() * 1_000_000,
        );
        let retry_at = now_s * 1_000_000 + i64::try_from(delay_us).expect("small");
        let fits = retry_at + i64::try_from(headroom_us).expect("small") <= case.deadline.unix_micros();
        let expected = (retries + 1 < case.rule.max_attempts && fits)
            .then(|| Ts::try_from(retry_at).expect("an instant"));

        prop_assert_eq!(case.decide(&SHORTEST), expected);
    }
}
