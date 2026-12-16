use std::sync::{Arc, Barrier};
use std::thread;

use super::*;
use crate::test_support::at;

const NOW: u64 = 1_800_000_000;

fn admit(
    cache: &JtiCache,
    client: &str,
    jti: &str,
    expires: u64,
    now: u64,
) -> Result<(), JtiRefusal> {
    cache.admit(client, jti, at(expires), at(now))
}

#[test]
fn the_capacity_is_one_hundred_thousand_live_assertions() {
    assert_eq!(JTI_CACHE_CAPACITY, 100_000);
}

#[test]
fn a_jti_is_admitted_once_until_its_assertion_expires() {
    let cache = JtiCache::new();
    assert_eq!(admit(&cache, "a", "j1", NOW + 60, NOW), Ok(()));
    assert_eq!(
        admit(&cache, "a", "j1", NOW + 60, NOW),
        Err(JtiRefusal::Replayed)
    );
    assert_eq!(
        admit(&cache, "a", "j1", NOW + 60, NOW + 59),
        Err(JtiRefusal::Replayed)
    );
}

#[test]
fn a_jti_is_admitted_again_once_the_expiry_of_its_first_assertion_has_come() {
    let cache = JtiCache::new();
    admit(&cache, "a", "j1", NOW + 60, NOW).unwrap();
    assert_eq!(admit(&cache, "a", "j1", NOW + 200, NOW + 60), Ok(()));
}

#[test]
fn a_jti_reused_with_a_later_expiry_while_the_first_is_live_is_still_a_replay() {
    let cache = JtiCache::new();
    admit(&cache, "a", "j1", NOW + 60, NOW).unwrap();
    assert_eq!(
        admit(&cache, "a", "j1", NOW + 200, NOW + 10),
        Err(JtiRefusal::Replayed)
    );
}

#[test]
fn a_jti_is_scoped_to_the_client_that_signed_it() {
    let cache = JtiCache::new();
    admit(&cache, "a", "j1", NOW + 60, NOW).unwrap();
    assert_eq!(admit(&cache, "b", "j1", NOW + 60, NOW), Ok(()));
    assert_eq!(admit(&cache, "a", "j2", NOW + 60, NOW), Ok(()));
}

#[test]
fn client_and_jti_are_not_run_together() {
    let cache = JtiCache::new();
    admit(&cache, "ab", "c", NOW + 60, NOW).unwrap();
    assert_eq!(admit(&cache, "a", "bc", NOW + 60, NOW), Ok(()));
}

fn fill(cache: &JtiCache, count: usize, expires: u64, now: u64) {
    for index in 0..count {
        admit(cache, "a", &format!("j{index}"), expires, now).unwrap();
    }
}

#[test]
fn a_new_assertion_is_refused_when_one_hundred_thousand_are_live() {
    let cache = JtiCache::new();
    fill(&cache, JTI_CACHE_CAPACITY - 1, NOW + 60, NOW);
    assert_eq!(admit(&cache, "a", "last", NOW + 60, NOW), Ok(()));
    assert_eq!(cache.live(at(NOW)), JTI_CACHE_CAPACITY);
    assert_eq!(
        admit(&cache, "a", "one-too-many", NOW + 60, NOW),
        Err(JtiRefusal::Full)
    );
    assert_eq!(cache.live(at(NOW)), JTI_CACHE_CAPACITY);
}

#[test]
fn a_full_cache_never_evicts_a_live_jti_so_that_it_could_be_replayed() {
    let cache = JtiCache::new();
    fill(&cache, JTI_CACHE_CAPACITY, NOW + 60, NOW);
    assert_eq!(
        admit(&cache, "a", "new", NOW + 120, NOW + 1),
        Err(JtiRefusal::Full)
    );
    assert_eq!(
        admit(&cache, "a", "j0", NOW + 60, NOW + 1),
        Err(JtiRefusal::Replayed)
    );
    assert_eq!(
        admit(
            &cache,
            "a",
            &format!("j{}", JTI_CACHE_CAPACITY - 1),
            NOW + 60,
            NOW + 1
        ),
        Err(JtiRefusal::Replayed)
    );
}

#[test]
fn entries_whose_expiry_has_come_free_their_slots() {
    let cache = JtiCache::new();
    fill(&cache, JTI_CACHE_CAPACITY, NOW + 60, NOW);
    assert_eq!(admit(&cache, "a", "after", NOW + 200, NOW + 60), Ok(()));
    assert_eq!(cache.live(at(NOW + 60)), 1);
}

#[test]
fn a_slot_is_freed_one_expiry_at_a_time() {
    let cache = JtiCache::new();
    admit(&cache, "a", "early", NOW + 60, NOW).unwrap();
    fill(&cache, JTI_CACHE_CAPACITY - 1, NOW + 120, NOW);
    assert_eq!(
        admit(&cache, "a", "x", NOW + 300, NOW + 59),
        Err(JtiRefusal::Full)
    );
    assert_eq!(admit(&cache, "a", "x", NOW + 300, NOW + 60), Ok(()));
    assert_eq!(
        admit(&cache, "a", "y", NOW + 300, NOW + 60),
        Err(JtiRefusal::Full)
    );
}

#[test]
fn of_many_threads_presenting_one_jti_exactly_one_is_admitted() {
    let cache = Arc::new(JtiCache::new());
    let barrier = Arc::new(Barrier::new(16));
    let handles: Vec<_> = (0..16)
        .map(|_| {
            let (cache, barrier) = (Arc::clone(&cache), Arc::clone(&barrier));
            thread::spawn(move || {
                barrier.wait();
                admit(&cache, "a", "j1", NOW + 60, NOW)
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == Err(JtiRefusal::Replayed))
            .count(),
        15
    );
}

#[test]
fn a_cache_of_a_given_capacity_admits_exactly_that_many_live_jtis() {
    let cache = JtiCache::with_capacity(3);
    assert_eq!(admit(&cache, "a", "j1", NOW + 60, NOW), Ok(()));
    assert_eq!(admit(&cache, "a", "j2", NOW + 60, NOW), Ok(()));
    assert_eq!(admit(&cache, "a", "j3", NOW + 60, NOW), Ok(()));
    assert_eq!(
        admit(&cache, "a", "j4", NOW + 60, NOW),
        Err(JtiRefusal::Full)
    );
    assert_eq!(cache.live(at(NOW)), 3);
}

#[test]
fn a_cache_one_under_its_capacity_still_admits_and_an_expired_jti_frees_its_slot() {
    let cache = JtiCache::with_capacity(2);
    assert_eq!(admit(&cache, "a", "j1", NOW + 10, NOW), Ok(()));
    assert_eq!(admit(&cache, "a", "j2", NOW + 60, NOW), Ok(()));
    assert_eq!(
        admit(&cache, "a", "j3", NOW + 60, NOW),
        Err(JtiRefusal::Full)
    );
    assert_eq!(admit(&cache, "a", "j3", NOW + 60, NOW + 10), Ok(()));
}
