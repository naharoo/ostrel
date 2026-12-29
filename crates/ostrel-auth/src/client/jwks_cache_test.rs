use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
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

// A fetch the test holds and releases.

struct HeldFetch {
    fetches: Arc<std::sync::atomic::AtomicUsize>,
    release: Arc<tokio::sync::Semaphore>,
    outcome: Result<KeySet, JwksFetchError>,
}

impl HeldFetch {
    fn answering(outcome: Result<KeySet, JwksFetchError>) -> Self {
        Self {
            fetches: Arc::default(),
            release: Arc::new(tokio::sync::Semaphore::new(0)),
            outcome,
        }
    }

    fn fetch_key_set(&self) -> FetchKeySet {
        let (fetches, release, outcome) = (
            Arc::clone(&self.fetches),
            Arc::clone(&self.release),
            self.outcome.clone(),
        );
        Arc::new(move || {
            fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (release, outcome) = (Arc::clone(&release), outcome.clone());
            Box::pin(async move {
                release.acquire().await.unwrap().forget();
                outcome
            })
        })
    }

    fn release(&self) {
        self.release.add_permits(1);
    }

    fn fetches(&self) -> usize {
        self.fetches.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

#[tokio::test]
async fn lookups_that_meet_a_held_fetch_share_it() {
    let held = HeldFetch::answering(Ok(set("a")));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut first = std::pin::pin!(cache.key_set(Some("a"), at(T0)));
    let mut second = std::pin::pin!(cache.key_set(Some("a"), at(T0)));

    assert!(poll_once(first.as_mut()).is_pending());
    assert!(poll_once(second.as_mut()).is_pending());
    held.release();

    assert!(first.await.is_ok());
    assert!(second.await.is_ok());
    assert_eq!(held.fetches(), 1);
}

#[tokio::test]
async fn lookups_that_meet_a_held_fetch_that_fails_get_no_fetch_of_their_own() {
    let held = HeldFetch::answering(Err(not_found()));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut first = std::pin::pin!(cache.key_set(Some("a"), at(T0)));
    let mut second = std::pin::pin!(cache.key_set(Some("a"), at(T0)));

    assert!(poll_once(first.as_mut()).is_pending());
    assert!(poll_once(second.as_mut()).is_pending());
    held.release();

    assert_eq!(first.await.err(), Some(JwksCacheError::Fetch(not_found())));
    assert_eq!(second.await.err(), Some(JwksCacheError::KeysUnavailable));
    assert_eq!(held.fetches(), 1);
}

#[tokio::test]
async fn a_warm_fetch_waits_for_a_lookup_fetch_in_flight_and_adds_none() {
    let held = HeldFetch::answering(Ok(set("a")));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut lookup = std::pin::pin!(cache.key_set(Some("a"), at(T0)));
    let mut warm = std::pin::pin!(cache.warm(at(T0)));

    assert!(poll_once(lookup.as_mut()).is_pending());
    assert!(poll_once(warm.as_mut()).is_pending());
    held.release();

    assert!(lookup.await.is_ok());
    assert_eq!(warm.await, Ok(()));
    assert_eq!(held.fetches(), 1);
}

#[tokio::test]
async fn warming_fetches_the_key_set_and_a_lookup_after_it_makes_no_fetch() {
    let (cache, fetcher) = cache(vec![Ok(set("a"))]);
    assert_eq!(cache.warm(at(T0)).await, Ok(()));
    assert_eq!(fetcher.fetches(), 1);
    assert!(cache.key_set(Some("a"), at(T0 + 1)).await.is_ok());
    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn warming_a_cache_that_holds_keys_fetches_nothing() {
    let (cache, fetcher) = cache(vec![Ok(set("a"))]);
    assert!(cache.key_set(Some("a"), at(T0)).await.is_ok());
    assert_eq!(cache.warm(at(T0 + 1)).await, Ok(()));
    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn a_failed_warm_fetch_is_reported_and_warming_again_is_not_held_to_the_refetch_interval() {
    let (cache, fetcher) = cache(vec![Err(not_found()), Ok(set("a"))]);
    assert_eq!(cache.warm(at(T0)).await, Err(not_found()));
    assert_eq!(cache.warm(at(T0 + 1)).await, Ok(()));
    assert_eq!(fetcher.fetches(), 2);
    assert!(cache.key_set(Some("a"), at(T0 + 1)).await.is_ok());
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn a_lookup_soon_after_a_failed_warm_fetch_makes_no_fetch() {
    let (cache, fetcher) = cache(vec![Err(not_found()), Ok(set("a"))]);
    assert_eq!(cache.warm(at(T0)).await, Err(not_found()));
    assert_eq!(
        cache.key_set(Some("a"), at(T0 + 29)).await.err(),
        Some(JwksCacheError::KeysUnavailable)
    );
    assert_eq!(fetcher.fetches(), 1);
}

// A cache that holds keys older than the refresh interval, whose refresh the test holds.

async fn cache_refreshing_under_a_held_fetch(refreshed: KeySet) -> (JwksCache, HeldFetch) {
    let held = HeldFetch::answering(Ok(refreshed));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    held.release();
    assert!(cache.key_set(Some("a"), at(T0)).await.is_ok());
    assert_eq!(held.fetches(), 1);
    (cache, held)
}

const PAST_REFRESH: u64 = T0 + 700;

#[tokio::test]
async fn a_known_kid_past_the_refresh_age_is_answered_while_another_lookup_holds_the_refresh() {
    let (cache, held) = cache_refreshing_under_a_held_fetch(set("a")).await;
    let mut refresh = std::pin::pin!(cache.key_set(Some("a"), at(PAST_REFRESH)));
    assert!(poll_once(refresh.as_mut()).is_pending());
    assert_eq!(held.fetches(), 2);

    let mut known = std::pin::pin!(cache.key_set(Some("a"), at(PAST_REFRESH)));
    let answer = poll_once(known.as_mut());
    held.release();

    assert!(matches!(answer, Poll::Ready(Ok(_))), "{answer:?}");
    assert!(refresh.await.is_ok());
    assert_eq!(held.fetches(), 2);
}

#[tokio::test]
async fn an_unknown_kid_waits_for_the_refresh_in_flight_and_is_judged_by_the_keys_it_fetched() {
    let (cache, held) = cache_refreshing_under_a_held_fetch(set("a")).await;
    let mut refresh = std::pin::pin!(cache.key_set(Some("a"), at(PAST_REFRESH)));
    assert!(poll_once(refresh.as_mut()).is_pending());

    let mut unknown = std::pin::pin!(cache.key_set(Some("b"), at(PAST_REFRESH)));
    assert!(poll_once(unknown.as_mut()).is_pending());
    held.release();

    assert!(refresh.await.is_ok());
    assert_eq!(
        unknown.await.err(),
        Some(JwksCacheError::UnknownKey {
            kid: Some("b".to_owned())
        })
    );
    assert_eq!(held.fetches(), 2);
}

#[tokio::test]
async fn a_waiter_whose_fetching_lookup_is_dropped_is_answered_by_the_fetch_that_went_on() {
    let held = HeldFetch::answering(Ok(set("a")));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut fetching = Box::pin(cache.key_set(Some("a"), at(T0)));
    assert!(poll_once(fetching.as_mut()).is_pending());
    let mut waiter = std::pin::pin!(cache.key_set(Some("a"), at(T0)));
    assert!(poll_once(waiter.as_mut()).is_pending());
    drop(fetching);

    held.release();

    assert!(waiter.await.is_ok());
    assert_eq!(held.fetches(), 1);
}

#[tokio::test]
async fn a_fetch_whose_lookup_is_dropped_goes_on_and_its_keys_land_in_the_cache() {
    let held = HeldFetch::answering(Ok(set("a")));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut dropped = Box::pin(cache.key_set(Some("a"), at(T0)));
    assert!(poll_once(dropped.as_mut()).is_pending());
    drop(dropped);
    held.release();

    assert!(cache.key_set(Some("a"), at(T0 + 1)).await.is_ok());
    assert!(cache.key_set(Some("a"), at(T0 + 2)).await.is_ok());

    assert_eq!(held.fetches(), 1);
}

#[tokio::test]
async fn a_dropped_lookup_leaves_one_attempt_with_its_result_and_the_backoff_runs_from_it() {
    let held = HeldFetch::answering(Err(not_found()));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut dropped = Box::pin(cache.key_set(Some("a"), at(T0)));
    assert!(poll_once(dropped.as_mut()).is_pending());
    drop(dropped);
    let mut joined = std::pin::pin!(cache.key_set(Some("a"), at(T0 + 1)));
    assert!(poll_once(joined.as_mut()).is_pending());
    held.release();

    assert_eq!(joined.await.err(), Some(JwksCacheError::KeysUnavailable));
    assert_eq!(held.fetches(), 1);
    assert_eq!(
        cache.key_set(Some("a"), at(T0 + 29)).await.err(),
        Some(JwksCacheError::KeysUnavailable)
    );
    assert_eq!(held.fetches(), 1);

    held.release();
    assert_eq!(
        cache.key_set(Some("a"), at(T0 + 30)).await.err(),
        Some(JwksCacheError::Fetch(not_found()))
    );
    assert_eq!(held.fetches(), 2);
}

#[tokio::test]
async fn a_dropped_warm_fetch_goes_on_and_fills_the_cache() {
    let held = HeldFetch::answering(Ok(set("a")));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut dropped = Box::pin(cache.warm(at(T0)));
    assert!(poll_once(dropped.as_mut()).is_pending());
    drop(dropped);
    held.release();

    assert_eq!(cache.warm(at(T0 + 1)).await, Ok(()));
    assert!(cache.key_set(Some("a"), at(T0 + 2)).await.is_ok());
    assert_eq!(held.fetches(), 1);
}

#[tokio::test]
async fn a_dropped_refresh_goes_on_and_a_refresh_after_it_makes_its_own_fetch() {
    let held = HeldFetch::answering(Ok(set("a")));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut dropped = Box::pin(cache.refresh(at(T0)));
    assert!(poll_once(dropped.as_mut()).is_pending());
    drop(dropped);
    let mut second = std::pin::pin!(cache.refresh(at(T0 + 1)));
    assert!(poll_once(second.as_mut()).is_pending());
    assert_eq!(held.fetches(), 1);

    held.release();
    held.release();

    assert_eq!(second.await, Ok(()));
    assert_eq!(held.fetches(), 2);
}

#[tokio::test]
async fn many_concurrent_lookups_of_one_key_set_cause_one_fetch() {
    let held = HeldFetch::answering(Ok(set("a")));
    let cache = JwksCache::new(held.fetch_key_set(), policy());
    let mut lookups = Vec::new();
    for _ in 0..5 {
        let mut lookup = Box::pin(cache.key_set(Some("a"), at(T0)));
        assert!(poll_once(lookup.as_mut()).is_pending());
        lookups.push(lookup);
    }
    assert_eq!(held.fetches(), 1);

    held.release();

    for lookup in lookups {
        assert!(lookup.await.is_ok());
    }
    assert_eq!(held.fetches(), 1);
}

#[tokio::test]
async fn a_made_up_kid_inside_the_min_refetch_interval_starts_no_fetch_while_a_refresh_is_held() {
    let (cache, held) = cache_refreshing_under_a_held_fetch(set("a")).await;
    let mut refresh = std::pin::pin!(cache.key_set(Some("a"), at(PAST_REFRESH)));
    assert!(poll_once(refresh.as_mut()).is_pending());

    let mut made_up = std::pin::pin!(cache.key_set(Some("zzz"), at(PAST_REFRESH + 1)));
    assert!(poll_once(made_up.as_mut()).is_pending());
    held.release();

    assert!(refresh.await.is_ok());
    assert_eq!(
        made_up.await.err(),
        Some(JwksCacheError::UnknownKey {
            kid: Some("zzz".to_owned())
        })
    );
    assert_eq!(held.fetches(), 2);
}

#[tokio::test]
async fn keys_whose_renewal_is_handed_to_the_background_are_served_however_old_they_are() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b"))]);
    let cache = Arc::new(cache);
    let _background = cache.refreshed_in_background();
    cache.key_set(Some("a"), at(T0)).await.unwrap();

    let served = cache.key_set(Some("a"), at(T0 + 100_000)).await.unwrap();

    assert!(served.contains_kid(Some("a")));
    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn keys_are_old_again_for_a_lookup_once_the_background_lets_go_of_them() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b"))]);
    let cache = Arc::new(cache);
    cache.key_set(Some("a"), at(T0)).await.unwrap();
    drop(cache.refreshed_in_background());

    let refreshed = cache.key_set(Some("b"), at(T0 + 600)).await.unwrap();

    assert!(refreshed.contains_kid(Some("b")));
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn an_unknown_kid_is_still_fetched_for_while_the_background_renews_the_keys() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b"))]);
    let cache = Arc::new(cache);
    let _background = cache.refreshed_in_background();
    cache.key_set(Some("a"), at(T0)).await.unwrap();

    let rotated = cache.key_set(Some("b"), at(T0 + 30)).await.unwrap();

    assert!(rotated.contains_kid(Some("b")));
    assert_eq!(fetcher.fetches(), 2);
}

#[tokio::test]
async fn a_refresh_fetches_though_keys_are_held_and_a_failed_one_keeps_them() {
    let (cache, fetcher) = cache(vec![Ok(set("a")), Ok(set("b")), Err(not_found())]);
    cache.key_set(Some("a"), at(T0)).await.unwrap();

    assert_eq!(cache.refresh(at(T0 + 1)).await, Ok(()));
    assert_eq!(cache.refresh(at(T0 + 2)).await, Err(not_found()));

    let held = cache.key_set(Some("b"), at(T0 + 3)).await.unwrap();
    assert!(held.contains_kid(Some("b")));
    assert_eq!(fetcher.fetches(), 3);
}

#[tokio::test]
async fn the_generation_moves_when_a_fetch_brings_other_keys_and_stays_when_it_brings_the_same() {
    let (cache, _fetcher) = cache(vec![
        Ok(set("a")),
        Ok(set("a")),
        Ok(TestKey::ed25519(2).key_set("a")),
    ]);
    cache.warm(at(T0)).await.unwrap();
    let first = cache.generation();

    cache.refresh(at(T0)).await.unwrap();
    let same = cache.generation();
    cache.refresh(at(T0)).await.unwrap();
    let rotated = cache.generation();

    assert_eq!((same, rotated), (first, first + 1));
}
