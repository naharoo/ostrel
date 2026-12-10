use std::num::NonZeroU32;
use std::time::{Duration, SystemTime};

use ostrel_config::ViolationKind;

use super::*;

const START: u64 = 1_800_000_000;

fn at_millis(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(START) + Duration::from_millis(millis)
}

fn limit(per_second: u32, burst: u32) -> RateLimit {
    RateLimit::new(
        NonZeroU32::new(per_second).unwrap(),
        NonZeroU32::new(burst).unwrap(),
    )
    .unwrap()
}

fn refused(per_second: u32, burst: u32) -> Vec<(String, ViolationKind)> {
    RateLimit::new(
        NonZeroU32::new(per_second).unwrap(),
        NonZeroU32::new(burst).unwrap(),
    )
    .expect_err("the rules refuse this limit")
    .violations
    .iter()
    .map(|violation| (violation.key().to_owned(), violation.kind().clone()))
    .collect()
}

#[test]
fn a_rate_a_node_cannot_space_is_refused_and_no_limit_is_built() {
    assert_eq!(
        refused(u32::MAX, 1),
        [(
            "auth.client.token_rate_per_second".to_owned(),
            ViolationKind::TooLarge { limit: 1_000_000 }
        )]
    );
    assert_eq!(
        refused(1_000_000_001, 1),
        [(
            "auth.client.token_rate_per_second".to_owned(),
            ViolationKind::TooLarge { limit: 1_000_000 }
        )]
    );
}

#[test]
fn a_burst_over_the_ceiling_of_its_rate_is_refused() {
    assert_eq!(
        refused(1, 61),
        [(
            "auth.client.token_burst".to_owned(),
            ViolationKind::TooLarge { limit: 60 }
        )]
    );
    assert_eq!(
        refused(1_000_000, u32::MAX),
        [(
            "auth.client.token_burst".to_owned(),
            ViolationKind::TooLarge { limit: 10_000 }
        )]
    );
}

#[test]
fn the_largest_limit_the_rules_allow_is_built() {
    assert_eq!(
        RateLimit::new(
            NonZeroU32::new(1_000_000).unwrap(),
            NonZeroU32::new(10_000).unwrap()
        ),
        Ok(RateLimit::of(
            NonZeroU32::new(1_000_000).unwrap(),
            NonZeroU32::new(10_000).unwrap()
        ))
    );
}

fn admit_times(limiter: &RateLimiter<String>, key: &str, times: u32, now: SystemTime) {
    for attempt in 0..times {
        assert_eq!(limiter.admit(key, now), Ok(()), "attempt {attempt}");
    }
}

#[test]
fn a_full_burst_is_admitted_at_one_instant() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "a", 40, at_millis(0));
}

#[test]
fn the_request_after_the_burst_is_refused_until_one_interval_has_passed() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "a", 40, at_millis(0));
    assert_eq!(
        limiter.admit("a", at_millis(0)),
        Err(RateLimited {
            retry_after: Duration::from_millis(50)
        })
    );
}

#[test]
fn the_retry_after_shrinks_as_time_passes() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "a", 40, at_millis(0));
    assert_eq!(
        limiter.admit("a", at_millis(30)),
        Err(RateLimited {
            retry_after: Duration::from_millis(20)
        })
    );
}

#[test]
fn one_interval_after_the_burst_admits_exactly_one_more() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "a", 40, at_millis(0));
    assert_eq!(limiter.admit("a", at_millis(50)), Ok(()));
    assert_eq!(
        limiter.admit("a", at_millis(50)),
        Err(RateLimited {
            retry_after: Duration::from_millis(50)
        })
    );
}

#[test]
fn a_steady_rate_at_the_limit_is_always_admitted() {
    let limiter = RateLimiter::new(limit(20, 1));
    for step in 0..200 {
        assert_eq!(
            limiter.admit("a", at_millis(step * 50)),
            Ok(()),
            "step {step}"
        );
    }
}

#[test]
fn a_burst_of_one_refuses_the_second_request_at_the_same_instant() {
    let limiter = RateLimiter::new(limit(20, 1));
    assert_eq!(limiter.admit("a", at_millis(0)), Ok(()));
    assert_eq!(
        limiter.admit("a", at_millis(0)),
        Err(RateLimited {
            retry_after: Duration::from_millis(50)
        })
    );
}

#[test]
fn an_idle_key_regains_its_whole_burst() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "a", 40, at_millis(0));
    admit_times(&limiter, "a", 40, at_millis(2_000));
}

#[test]
fn keys_are_limited_independently() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "a", 40, at_millis(0));
    assert_eq!(limiter.admit("b", at_millis(0)), Ok(()));
}

#[test]
fn a_refused_request_does_not_consume_the_limit() {
    let limiter = RateLimiter::new(limit(20, 1));
    assert_eq!(limiter.admit("a", at_millis(0)), Ok(()));
    for _ in 0..10 {
        assert_eq!(
            limiter.admit("a", at_millis(10)),
            Err(RateLimited {
                retry_after: Duration::from_millis(40)
            })
        );
    }
    assert_eq!(limiter.admit("a", at_millis(50)), Ok(()));
}

#[test]
fn a_clock_that_went_back_counts_as_no_time_elapsed() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "a", 40, at_millis(10_000));
    assert_eq!(
        limiter.admit("a", at_millis(0)),
        Err(RateLimited {
            retry_after: Duration::from_millis(50)
        })
    );
    assert_eq!(limiter.admit("b", at_millis(0)), Ok(()));
    assert_eq!(limiter.admit("a", at_millis(10_050)), Ok(()));
}

#[test]
fn a_rate_that_does_not_divide_a_second_rounds_the_interval_down() {
    let limiter = RateLimiter::new(limit(3, 1));
    assert_eq!(limiter.admit("a", at_millis(0)), Ok(()));
    assert_eq!(
        limiter.admit("a", at_millis(0)),
        Err(RateLimited {
            retry_after: Duration::from_nanos(333_333_333)
        })
    );
}

#[test]
fn a_time_at_the_end_of_the_representable_range_is_refused() {
    let limiter = RateLimiter::new(limit(20, 40));
    let last = SystemTime::UNIX_EPOCH
        .checked_add(Duration::new(i64::MAX.unsigned_abs(), 999_999_999))
        .unwrap();
    assert_eq!(
        limiter.admit("a", last),
        Err(RateLimited {
            retry_after: Duration::from_millis(50)
        })
    );
}

#[test]
fn idle_keys_are_forgotten_once_the_limiter_tracks_many_keys() {
    let limiter = RateLimiter::new(limit(20, 40));
    for key in 0..PRUNE_THRESHOLD {
        assert_eq!(limiter.admit(&key.to_string(), at_millis(0)), Ok(()));
    }
    assert_eq!(limiter.tracked_keys(), PRUNE_THRESHOLD);
    assert_eq!(limiter.admit("late", at_millis(50)), Ok(()));
    assert_eq!(limiter.tracked_keys(), 1);
}

#[test]
fn busy_keys_survive_pruning() {
    let limiter = RateLimiter::new(limit(20, 40));
    admit_times(&limiter, "busy", 40, at_millis(0));
    for key in 1..PRUNE_THRESHOLD {
        assert_eq!(limiter.admit(&key.to_string(), at_millis(0)), Ok(()));
    }
    assert_eq!(limiter.admit("late", at_millis(50)), Ok(()));
    assert_eq!(limiter.tracked_keys(), 2);
    assert_eq!(limiter.admit("busy", at_millis(50)), Ok(()));
    assert_eq!(
        limiter.admit("busy", at_millis(50)),
        Err(RateLimited {
            retry_after: Duration::from_millis(50)
        })
    );
}

#[test]
fn pruning_waits_until_the_tracked_keys_double() {
    let limiter = RateLimiter::new(limit(20, 40));
    for key in 0..PRUNE_THRESHOLD {
        assert_eq!(limiter.admit(&key.to_string(), at_millis(0)), Ok(()));
    }
    assert_eq!(limiter.admit("still-busy-neighbours", at_millis(1)), Ok(()));
    assert_eq!(limiter.admit("all-idle", at_millis(100)), Ok(()));
    assert_eq!(limiter.tracked_keys(), PRUNE_THRESHOLD + 2);
}
