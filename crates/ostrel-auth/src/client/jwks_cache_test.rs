use std::time::Duration;

use ostrel_config::JwksConfig;

use super::*;
use crate::test_support::{FakeFetcher, TestKey, at, not_found};

const T0: u64 = 1_800_000_000;

fn policy() -> JwksRefreshPolicy {
    JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap()
}

fn set(kid: &str) -> KeySet {
    TestKey::ed25519(1).key_set(kid)
}

fn cache(answers: Vec<Result<KeySet, JwksFetchError>>) -> (JwksCache, FakeFetcher) {
    let fetcher = FakeFetcher::answering(answers);
    (JwksCache::new(fetcher.fetch_key_set(), policy()), fetcher)
}

#[test]
fn policy_rejects_zero_intervals() {
    assert_eq!(
        JwksRefreshPolicy::new(Duration::ZERO, Duration::from_secs(30)).unwrap_err(),
        JwksRefreshPolicyError::ZeroRefreshInterval
    );
    assert_eq!(
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::ZERO).unwrap_err(),
        JwksRefreshPolicyError::ZeroMinRefetchInterval
    );
}

#[test]
fn policy_comes_from_the_jwks_config() {
    assert_eq!(
        JwksRefreshPolicy::try_from(&JwksConfig::default()),
        Ok(policy())
    );
}

#[tokio::test]
async fn the_first_lookup_fetches_and_later_ones_reuse_the_keys() {
    let (cache, fetcher) = cache(vec![Ok(set("a"))]);
    for (kid, offset) in [(Some("a"), 0), (Some("a"), 599), (None, 599)] {
        assert_eq!(
            cache
                .key_set(kid, at(T0 + offset))
                .await
                .map(|keys| keys.contains_kid(Some("a"))),
            Ok(true)
        );
    }
    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn keys_older_than_the_refresh_interval_are_fetched_again() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b"))]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    let refreshed = cache.key_set(Some("b"), at(T0 + 600)).await.unwrap();
    assert!(refreshed.contains_kid(Some("b")));
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn an_unknown_kid_refetches_once_the_min_refetch_interval_has_passed() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b"))]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    let refetched = cache.key_set(Some("b"), at(T0 + 30)).await.unwrap();
    assert!(refetched.contains_kid(Some("b")));
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn an_unknown_kid_within_the_min_refetch_interval_does_not_refetch() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b"))]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    for offset in [1, 10, 29] {
        assert_eq!(
            cache.key_set(Some("b"), at(T0 + offset)).await.unwrap_err(),
            JwksCacheError::UnknownKey {
                kid: Some("b".to_owned())
            }
        );
    }
    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn a_refetch_that_still_lacks_the_kid_returns_the_new_keys() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("c"))]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    let refetched = cache.key_set(Some("b"), at(T0 + 30)).await.unwrap();
    assert!(refetched.contains_kid(Some("c")));
    assert!(!refetched.contains_kid(Some("b")));
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn a_failed_first_fetch_reports_the_fetch_error() {
    let (cache, _) = cache(vec![Err(not_found())]);
    assert_eq!(
        cache.key_set(Some("a"), at(T0)).await.unwrap_err(),
        JwksCacheError::Fetch(not_found())
    );
}

#[tokio::test]
async fn a_failed_fetch_is_not_retried_within_the_min_refetch_interval() {
    let (cache, fetcher) = cache(vec![Err(not_found()), Ok(set("a"))]);
    assert_eq!(
        cache.key_set(Some("a"), at(T0)).await.unwrap_err(),
        JwksCacheError::Fetch(not_found())
    );
    assert_eq!(
        cache.key_set(Some("a"), at(T0 + 29)).await.unwrap_err(),
        JwksCacheError::KeysUnavailable
    );
    assert_eq!(fetcher.fetches(), 1);
    assert_eq!(
        cache
            .key_set(Some("a"), at(T0 + 30))
            .await
            .map(|keys| keys.contains_kid(Some("a"))),
        Ok(true)
    );
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn a_failed_refresh_keeps_serving_the_previous_keys() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Err(not_found())]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    let stale = cache.key_set(Some("a"), at(T0 + 700)).await.unwrap();
    assert!(stale.contains_kid(Some("a")));
    assert_eq!(fetcher.fetches(), 2);
    assert_eq!(
        cache
            .key_set(Some("a"), at(T0 + 710))
            .await
            .map(|keys| keys.contains_kid(Some("a"))),
        Ok(true)
    );
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn a_failed_refetch_for_an_unknown_kid_reports_the_fetch_error() {
    let (cache, _) = cache(vec![Ok(set("a")), Err(not_found())]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    assert_eq!(
        cache.key_set(Some("b"), at(T0 + 30)).await.unwrap_err(),
        JwksCacheError::Fetch(not_found())
    );
}

#[tokio::test]
async fn a_clock_that_went_back_does_not_trigger_a_refetch() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b"))]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    assert_eq!(
        cache.key_set(Some("b"), at(T0 - 100)).await.unwrap_err(),
        JwksCacheError::UnknownKey {
            kid: Some("b".to_owned())
        }
    );
    assert_eq!(fetcher.fetches(), 1);
}
